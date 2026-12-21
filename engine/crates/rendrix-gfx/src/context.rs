//! wgpu device creation, windowed and headless.

use std::sync::{Arc, Mutex};

/// What the driver reported about a device outside any call: its loss, and errors no error scope
/// caught. Every holder of a [`GpuContext`] clone sees the same state.
#[derive(Default)]
pub struct DeviceHealth {
    lost: Mutex<Option<String>>,
    errors: Mutex<Vec<String>>,
}

/// Uncaught errors kept for DevTools; later ones are only counted by the log.
const MAX_ERRORS: usize = 32;

impl DeviceHealth {
    pub fn lost(&self) -> Option<String> {
        self.lost.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Record the loss of the device (also how tests simulate one). The first reason wins.
    pub fn mark_lost(&self, reason: String) {
        self.lost.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(reason);
    }

    pub fn errors(&self) -> Vec<String> {
        self.errors.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn error(&self, e: String) {
        let mut errors = self.errors.lock().unwrap_or_else(|e| e.into_inner());
        if errors.len() < MAX_ERRORS {
            eprintln!("[rendrix] GPU error: {e}");
            errors.push(e);
        }
    }
}

#[derive(Clone)]
pub struct GpuContext {
    pub health: Arc<DeviceHealth>,
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// Create a context; pass a surface when it must be presentable on it. Blocks on the adapter
    /// and device requests, so it is native-only: the web target must use [`GpuContext::new_async`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(compatible_surface: Option<&wgpu::Surface<'_>>, instance: Option<wgpu::Instance>) -> Result<GpuContext, String> {
        pollster::block_on(GpuContext::new_async(compatible_surface, instance))
    }

    /// Async form of [`GpuContext::new`]; the only option in a browser, where nothing may block.
    pub async fn new_async(compatible_surface: Option<&wgpu::Surface<'_>>, instance: Option<wgpu::Instance>) -> Result<GpuContext, String> {
        let instance = if let Some(i) = instance {
            i
        } else {
            let desc = wgpu::InstanceDescriptor { backends: default_backends(), ..Default::default() };
            // The browser may expose `navigator.gpu` without being able to create an adapter
            // (e.g. headless SwiftShader); detect real support so the WebGL2 fallback is used.
            // `Instance::new` would lock onto the WebGPU-only path from the property alone.
            #[cfg(target_arch = "wasm32")]
            {
                wgpu::util::new_instance_with_webgpu_detection(&desc).await
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                wgpu::Instance::new(&desc)
            }
        };
        let adapter = match instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface,
                force_fallback_adapter: false,
            })
            .await
        {
            Ok(adapter) => adapter,
            // No hardware adapter on any enabled backend: a software rasterizer (lavapipe, WARP)
            // still draws pixels, which beats refusing to start.
            Err(first) => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface,
                    force_fallback_adapter: true,
                })
                .await
                .map_err(|_| format!("no suitable GPU adapter: {first}"))?,
        };
        // WebGL2 (the fallback where WebGPU is unavailable) cannot honour the desktop defaults.
        #[cfg(target_arch = "wasm32")]
        let required_limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let required_limits = mobile_limits(&adapter);
        #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
        let required_limits = desktop_limits(&adapter.limits());
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("rendrix device"),
                required_features: adapter.features() & optional_features(),
                required_limits,
                memory_hints: wgpu::MemoryHints::default(),
                trace: wgpu::Trace::Off,
            })
            .await
            .map_err(|e| format!("request device: {e}"))?;
        let health = Arc::new(DeviceHealth::default());
        // The default handler aborts the process; a rejected command only loses that command.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let h = health.clone();
            device.on_uncaptured_error(Box::new(move |e| h.error(e.to_string())));
            let h = health.clone();
            device.set_device_lost_callback(move |reason, message| {
                if !matches!(reason, wgpu::DeviceLostReason::Destroyed) {
                    h.mark_lost(message);
                }
            });
        }
        Ok(GpuContext { health, instance, adapter, device, queue })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn headless() -> Result<GpuContext, String> {
        GpuContext::new(None, None)
    }

    pub fn adapter_name(&self) -> String {
        let i = self.adapter.get_info();
        format!("{} ({:?})", i.name, i.backend)
    }
}

/// Features enabled when the adapter has them: the ones the WebGPU standard defines, which
/// applications can then ask for. Nothing in the renderer depends on them.
pub fn optional_features() -> wgpu::Features {
    if cfg!(target_arch = "wasm32") {
        return wgpu::Features::empty();
    }
    wgpu::Features::DEPTH_CLIP_CONTROL
        | wgpu::Features::DEPTH32FLOAT_STENCIL8
        | wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::TEXTURE_COMPRESSION_ETC2
        | wgpu::Features::TEXTURE_COMPRESSION_ASTC
        | wgpu::Features::TIMESTAMP_QUERY
        | wgpu::Features::INDIRECT_FIRST_INSTANCE
        | wgpu::Features::SHADER_F16
        | wgpu::Features::RG11B10UFLOAT_RENDERABLE
        | wgpu::Features::BGRA8UNORM_STORAGE
        | wgpu::Features::FLOAT32_FILTERABLE
        | wgpu::Features::DUAL_SOURCE_BLENDING
}

/// Phone GPUs routinely miss the desktop default limits; older GLES devices also lack storage
/// buffers, in which case the renderer takes its compatibility shader.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn mobile_limits(adapter: &wgpu::Adapter) -> wgpu::Limits {
    let have = adapter.limits();
    let base = if have.max_storage_buffers_per_shader_stage == 0 || adapter.get_info().backend == wgpu::Backend::Gl {
        wgpu::Limits::downlevel_webgl2_defaults()
    } else {
        wgpu::Limits::downlevel_defaults()
    };
    base.using_resolution(have)
}

/// Desktop limits: the full defaults whenever the adapter meets them (every Vulkan, Metal and D3D12
/// adapter), otherwise the largest set it can honour. Asking for more than a GLES-class adapter
/// reports makes `request_device` fail, and the renderer already has a shader path for devices
/// without storage buffers.
#[cfg_attr(any(target_os = "android", target_os = "ios", target_arch = "wasm32"), allow(dead_code))]
fn desktop_limits(have: &wgpu::Limits) -> wgpu::Limits {
    let want = wgpu::Limits::default();
    if want.check_limits(have) {
        // Sizes are free to raise and matter to canvases and WebGPU applications.
        return wgpu::Limits {
            max_texture_dimension_2d: have.max_texture_dimension_2d,
            max_buffer_size: have.max_buffer_size,
            max_storage_buffer_binding_size: have.max_storage_buffer_binding_size,
            ..want
        };
    }
    let base = if have.max_storage_buffers_per_shader_stage == 0 { wgpu::Limits::downlevel_webgl2_defaults() } else { wgpu::Limits::downlevel_defaults() };
    base.using_resolution(have.clone())
}

/// Native: the platform's primary APIs, plus GL (EGL) on Linux and the BSDs.
///
/// `Backends::PRIMARY` leaves GL out, so a Linux machine without a Vulkan driver (older Intel
/// graphics, a VM, a stripped-down container) would find no adapter and the application could not
/// open a window. wgpu ranks adapters by device type, so a working Vulkan GPU still wins. Web: WebGPU where the browser has it, otherwise WebGL2.
pub fn default_backends() -> wgpu::Backends {
    #[cfg(target_arch = "wasm32")]
    {
        wgpu::Backends::BROWSER_WEBGPU | wgpu::Backends::GL
    }
    // Android: Vulkan, with GLES for older devices and emulators.
    #[cfg(target_os = "android")]
    {
        wgpu::Backends::VULKAN | wgpu::Backends::GL
    }
    #[cfg(all(unix, not(any(target_os = "android", target_os = "ios", target_os = "macos"))))]
    {
        wgpu::Backends::PRIMARY | wgpu::Backends::GL
    }
    #[cfg(not(any(all(unix, not(any(target_os = "android", target_os = "ios", target_os = "macos"))), target_os = "android", target_arch = "wasm32")))]
    {
        wgpu::Backends::PRIMARY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capable_adapter_gets_the_full_defaults() {
        assert_eq!(desktop_limits(&wgpu::Limits::default()), wgpu::Limits::default());
    }

    #[test]
    fn gles_class_adapter_is_not_asked_for_more_than_it_has() {
        let have = wgpu::Limits::downlevel_webgl2_defaults();
        let got = desktop_limits(&have);
        assert!(got.check_limits(&have));
        assert_eq!(got.max_storage_buffers_per_shader_stage, 0);
    }

    #[test]
    fn downlevel_adapter_with_storage_buffers_keeps_them() {
        let have = wgpu::Limits::downlevel_defaults();
        let got = desktop_limits(&have);
        assert!(got.check_limits(&have));
        assert!(got.max_storage_buffers_per_shader_stage > 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_keeps_gl_as_a_fallback_backend() {
        assert!(default_backends().contains(wgpu::Backends::GL | wgpu::Backends::VULKAN));
    }
}
