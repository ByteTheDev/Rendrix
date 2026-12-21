//! Headless inspector (D3): an on-demand JSON snapshot of live engine state.
//!
//! [`snapshot`] reads PUBLIC engine APIs only and never mutates the session: it is safe to call
//! from a debugger command, a `--inspect` dump path, or a test. It performs no work unless
//! called, so production frames pay zero cost (there is no overlay, no polling, no per-frame
//! hook — the overlay concept from the plan is intentionally a snapshot tool, not an in-frame
//! view, so measured frame budgets are never perturbed).
//!
//! Contents: viewport, [`EngineStats`](rendrix_core::EngineStats) (frames, restyles, layouts,
//! style/layout/paint micros, `shape_count`/`cache_hits`/`cache_len`), display-list length, a
//! bounded node table (tag, id/class attrs, border-box rect, `display`) with the total node
//! count, focus, the JS engine name, JS heap bytes, pending timer/frame work, and the most
//! recent console entries (errors included) from the host console log.

use crate::session::Session;
use serde_json::{json, Value};

/// Maximum nodes described individually; `node_count` always reports the full total.
pub const MAX_NODES: usize = 500;
/// Maximum console entries (most recent) included.
pub const MAX_CONSOLE: usize = 20;

/// The graphics side of a session: adapter, resources, memory, canvas backends, shader errors and,
/// while `Session::measure_gpu` is set, the last frame's draws, passes, layers and timings.
pub fn graphics(session: &Session) -> Value {
    let e = session.engine.borrow();
    // The web target has neither WebGPU nor shaders, so only the frame counters apply there.
    #[cfg(target_arch = "wasm32")]
    let mut v = json!({ "adapter": null });
    #[cfg(not(target_arch = "wasm32"))]
    let mut v = {
        let mut v = rendrix_js::webgpu::stats_json(&session.js.host.borrow().gpu.borrow(), &e);
        v["adapter"] = e.gpu.as_ref().map_or(Value::Null, |ctx| {
            let mut a = rendrix_js::webgpu::adapter_info(ctx);
            for k in ["limits", "defaults"] {
                a.as_object_mut().unwrap().remove(k);
            }
            a
        });
        v
    };
    v["device_errors"] = json!(e.gpu.as_ref().map(|ctx| ctx.health.errors()).unwrap_or_default());
    v["frame"] = session.rendered.map_or(Value::Null, |(f, textures)| {
        json!({
            "draws": f.draws,
            "instances": f.instances,
            "passes": f.passes,
            "layers": f.layers,
            "layers_reused": f.layers_reused,
            "layer_cache_bytes": f.layer_cache_bytes,
            "meshes_3d": f.meshes_3d,
            "damaged_pixels": f.damaged_pixels,
            "pixels": f.pixels,
            "cpu_micros": f.cpu_micros,
            "gpu_micros": f.gpu_micros,
            "texture_bytes": textures,
        })
    });
    v
}

pub fn snapshot(session: &Session) -> Value {
    let e = session.engine.borrow();
    let stats = &e.stats;
    let root = e.doc.root();
    let all = e.doc.depth_first(root);
    let node_count = all.len();
    let mut element_count = 0usize;
    let mut nodes = Vec::new();
    for id in all {
        let Some(tag) = e.doc.tag(id).map(str::to_string) else {
            continue;
        };
        element_count += 1;
        if nodes.len() >= MAX_NODES {
            continue;
        }
        nodes.push(json!({
            "tag": tag,
            "id": e.doc.get_attr(id, "id").unwrap_or(""),
            "class": e.doc.get_attr(id, "class").unwrap_or(""),
            "rect": e.element_rect(id),
            "display": e.computed_value(id, "display"),
        }));
    }
    let (vw, vh) = e.viewport;
    let display_items = e.display_list().items.len();
    let focused = e.doc.focused();
    let tick = session.js.tick_info();
    let console: Vec<Value> = session
        .js
        .host
        .borrow()
        .console
        .iter()
        .rev()
        .take(MAX_CONSOLE)
        .rev()
        .map(|(level, msg)| json!({ "level": level, "message": msg }))
        .collect();
    let errors: Vec<&Value> = console.iter().filter(|c| c["level"] == "error").collect();
    let snapshot = json!({
        "app": session.bundle_name,
        "viewport": { "width": vw, "height": vh, "scale": e.scale, "dark": e.dark },
        "stats": {
            "frames": stats.frames,
            "restyles": stats.restyles,
            "layouts": stats.layouts,
            "full_restyles": stats.full_restyles,
            "last_style_micros": stats.last_style_micros,
            "last_layout_micros": stats.last_layout_micros,
            "last_paint_micros": stats.last_paint_micros,
            "shape_count": stats.shape_count,
            "cache_hits": stats.cache_hits,
            "cache_len": stats.cache_len,
        },
        "display_items": display_items,
        "node_count": node_count,
        "element_count": element_count,
        "nodes_truncated": element_count > nodes.len(),
        "nodes": nodes,
        "focused": focused,
        "js": {
            "engine": session.js.engine_name(),
            "memory_bytes": session.js.memory_usage(),
            "memory_details": serde_json::from_str::<Value>(&session.js.memory_stats_json()).unwrap_or(Value::Null),
            "wants_frame": tick.wants_frame,
            "next_timer_ms": tick.next_timer_ms,
            "pending_io": tick.pending_io,
        },
        "resources": session.js.host.borrow().resource_stats_json(),
        "permissions": session.js.host.borrow().permissions.to_json(),
        "console": console,
        "recent_errors": errors,
    });
    #[cfg(feature = "native-modules")]
    let snapshot = {
        let mut snapshot = snapshot;
        snapshot["nativeModules"] = session.js.native_diagnostics().into();
        snapshot
    };
    snapshot
}
