//! JS bridge for the engine-owned CPU and GPU scene descriptions.
use crate::engine_trait::Val;
use crate::host::{base64_decode, DomHost};
use rendrix_core::Engine;
use rendrix_gfx::{canvas, canvas_scene::CanvasScene};

fn attr_dim(engine: &rendrix_core::Engine, n: u32, name: &str, def: f32) -> u32 {
    engine
        .doc
        .get_attr(n, name)
        .and_then(|s| s.trim().parse::<f64>().ok())
        .unwrap_or(def as f64)
        .max(0.0)
        .min(canvas::MAX_CANVAS_DIM as f64) as u32
}

/// Route a `scene3d_*` op. Returns `None` when `op` is not a scene op.
pub fn scene_op(host: &DomHost, op: &str, args: &[Val]) -> Option<Result<Val, String>> {
    if !op.starts_with("scene3d_") {
        return None;
    }
    Some(run(host, op, args))
}

fn run(host: &DomHost, op: &str, args: &[Val]) -> Result<Val, String> {
    match op {
        "scene3d_upsert" => {
            let n = node(args, 0)?;
            let json = str_of(args, 1);
            upsert(host, n, &json)?;
            Ok(Val::Undefined)
        }
        "scene3d_remove" => {
            let n = node(args, 0)?;
            host.engine.borrow_mut().remove_scene(n);
            Ok(Val::Undefined)
        }
        "scene3d_get" => {
            let n = node(args, 0)?;
            match host.engine.borrow().canvas_scenes.get(&n) {
                Some(st) => Ok(Val::Str(st.canonical_json())),
                None => Ok(Val::Null),
            }
        }
        "scene3d_texture" => {
            let id = num_arg(args, 0)? as u32;
            let payload = base64_decode(&str_of(args, 1)).ok_or_else(|| {
                "EncodingError: scene3d_texture payload is not valid base64".to_string()
            })?;
            let w = num_arg(args, 2)? as u32;
            let h = num_arg(args, 3)? as u32;
            host.engine
                .borrow_mut()
                .scenes_mut()
                .set_scene_texture(id, payload, w, h)?;
            // Invalidate cached images using this material so the GPU pass re-uploads.
            host.engine.borrow_mut().doc.dirty.paint = true;
            Ok(Val::Undefined)
        }
        "scene3d_texture_remove" => {
            let id = num_arg(args, 0)? as u32;
            let mut engine = host.engine.borrow_mut();
            engine.scenes_mut().remove_scene_texture(id);
            engine.doc.dirty.paint = true;
            Ok(Val::Undefined)
        }
        "scene3d_gltf" => {
            // Static glTF into the GPU scene store. The host must be a GPU scene host: the CPU
            // canvas rasterizer does not understand glTF node matrices.
            let n = node(args, 0)?;
            let src = str_of(args, 1);
            let desc = args.get(2).and_then(|v| v.as_str()).unwrap_or("{}");
            {
                let e = host.engine.borrow();
                let tag = e.doc.tag(n);
                if !e.doc.is_alive(n) || !matches!(tag, Some("rendrix-scene")) {
                    // `<canvas data-3d>` too, but only when the attribute is present.
                    let data_3d = e.doc.get_attr(n, "data-3d").is_some();
                    if tag != Some("canvas") || !data_3d {
                        return Err("NotSupportedError: glTF scenes need a GPU scene host (<rendrix-scene> or <canvas data-3d>)".to_string());
                    }
                }
            }
            let bytes = if let Some(rest) = src.strip_prefix("data:") {
                rest.split_once(',')
                    .filter(|(meta, _)| meta.ends_with(";base64"))
                    .and_then(|(_, data)| base64_decode(data))
                    .ok_or_else(|| "EncodingError: the glTF data: URL must be base64".to_string())?
            } else if !src.contains("://") {
                host.engine
                    .borrow()
                    .read_asset(&src)
                    .ok_or_else(|| format!("NotFoundError: asset '{src}' is not in the bundle"))?
            } else {
                return Err(
                    "NotSupportedError: load glTF from a bundled asset or a data: URL".to_string(),
                );
            };
            let loaded = rendrix_gfx::gltf::load(&bytes, desc)?;
            let mut engine = host.engine.borrow_mut();
            let json = engine.scenes_mut().upsert_gltf(n as u64, loaded)?;
            engine.canvas_scenes.remove(&n);
            engine.doc.dirty.paint = true;
            Ok(Val::Str(json))
        }
        _ => Err(format!("unknown native operation '{op}'")),
    }
}

fn node(args: &[Val], i: usize) -> Result<u32, String> {
    args.get(i)
        .and_then(|v| v.as_f64())
        .map(|n| n as u32)
        .ok_or_else(|| format!("TypeError: scene op argument {i} must be a node id"))
}

fn num_arg(args: &[Val], i: usize) -> Result<f64, String> {
    args.get(i)
        .and_then(|v| v.as_f64())
        .ok_or_else(|| format!("TypeError: scene op argument {i} must be a number"))
}

fn str_of(args: &[Val], i: usize) -> String {
    args.get(i)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn upsert(host: &DomHost, n: u32, json: &str) -> Result<(), String> {
    {
        let e = host.engine.borrow();
        let tag = e.doc.tag(n);
        if !e.doc.is_alive(n) || !matches!(tag, Some("canvas") | Some("rendrix-scene")) {
            return Err("InvalidStateError: scene host element is not in the document".to_string());
        }
    }
    let scene = CanvasScene::parse(json)?;
    let mut engine = host.engine.borrow_mut();
    // CPU validation has historically been authoritative. Never leave the previous
    // GPU scene visible if the GPU schema rejects a replacement.
    if let Err(e) = engine
        .scenes_mut()
        .upsert_json(n as u64, &scene.canonical_json())
    {
        engine.scenes_mut().remove(n as u64);
        eprintln!("[rendrix] GPU scene bridge rejected scene {n}: {e}");
    }
    engine.canvas_scenes.insert(n, scene);
    engine.doc.dirty.paint = true;
    Ok(())
}

fn size(engine: &Engine, node: u32) -> (u32, u32) {
    (
        attr_dim(engine, node, "width", 300.0),
        attr_dim(engine, node, "height", 150.0),
    )
}

/// Only visit scene hosts. GC handles both CPU scenes and GPU-only glTF hosts.
pub fn sync_scenes(engine: &mut Engine) {
    if engine.canvas_scenes.iter().any(|(&n, scene)| {
        engine.doc.tag(n) == Some("canvas")
            && scene.dirty(size(engine, n))
            && engine.doc.is_connected(n)
    }) {
        engine.doc.dirty.paint = true;
    }
}

pub fn flush_scenes(engine: &Engine) {
    for (&n, scene) in &engine.canvas_scenes {
        if engine.doc.tag(n) == Some("canvas") && engine.doc.is_connected(n) {
            scene.flush(&engine.canvases, n, size(engine, n));
        }
    }
}
