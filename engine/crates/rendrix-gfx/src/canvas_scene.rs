//! CPU fallback for canvas-hosted scenes and the JS scene schema.
//! A new description or backing size invalidates the rasterized bitmap.

use crate::canvas::{self, Paint};
use std::cell::Cell;

pub struct CanvasScene {
    desc: SceneFile,
    last_size: Cell<Option<(u32, u32)>>,
}

impl CanvasScene {
    pub fn parse(json: &str) -> Result<Self, String> {
        Ok(Self {
            desc: parse_scene(json)?,
            last_size: Cell::new(None),
        })
    }

    pub fn canonical_json(&self) -> String {
        canonical_json(&self.desc)
    }

    pub fn dirty(&self, size: (u32, u32)) -> bool {
        self.last_size.get() != Some(size)
    }

    pub fn flush(&self, canvases: &canvas::CanvasStore, node: u32, size: (u32, u32)) {
        if !self.dirty(size) {
            return;
        }
        self.last_size.set(Some(size));
        let (w, h) = size;
        // A transparent feature probe must never erase existing 2D content.
        if w == 0 || h == 0 || (self.desc.meshes.is_empty() && self.desc.background[3] <= 0.0) {
            return;
        }
        canvases.with_canvas(node, w, h, |c| paint_scene(c, &self.desc, w, h));
    }
}

#[derive(Clone, Debug)]
struct Camera {
    fov_y: f32,
    near: f32,
    far: f32,
    pos: [f32; 3],
    look_at: [f32; 3],
}

impl Default for Camera {
    fn default() -> Camera {
        Camera {
            fov_y: 45.0,
            near: 0.1,
            far: 100.0,
            pos: [0.0, 0.0, 5.0],
            look_at: [0.0, 0.0, 0.0],
        }
    }
}

#[derive(Clone, Debug)]
enum Geo {
    Box([f32; 3]),
    Plane([f32; 2]),
    Sphere(f32),
    Tris(Vec<[f32; 3]>, Option<Vec<[u32; 3]>>),
}

#[derive(Clone, Debug)]
struct Material {
    texture_id: Option<u32>,
    color: [f32; 4],
    emissive: f32,
    /// GPU face-cull mode: none | back | front.
    cull: String,
}

/// Light description shared by the CPU rasterizer and the GPU viewport. The CPU path
/// uses only the first directional light; the GPU path shades all of them.
#[derive(Clone, Debug)]
enum JLight {
    Directional {
        dir: [f32; 3],
        color: [f32; 3],
        intensity: f32,
    },
    Ambient {
        color: [f32; 3],
        intensity: f32,
    },
    Point {
        pos: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        range: f32,
    },
}

#[derive(Clone, Debug)]
struct Transform {
    pos: [f32; 3],
    rot_deg: [f32; 3],
    scale: [f32; 3],
}

#[derive(Clone, Debug)]
struct Mesh {
    geo: Geo,
    mat: Material,
    xf: Transform,
}

#[derive(Clone, Debug)]
struct SceneFile {
    camera: Camera,
    meshes: Vec<Mesh>,
    light_dir: [f32; 3],
    lights: Vec<JLight>,
    background: [f32; 4],
}

fn num(v: &serde_json::Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32).filter(|n| n.is_finite())
}

fn vec3(v: &serde_json::Value, def: [f32; 3]) -> [f32; 3] {
    match v.as_array() {
        Some(a) if a.len() >= 3 => [
            num(&a[0]).unwrap_or(def[0]),
            num(&a[1]).unwrap_or(def[1]),
            num(&a[2]).unwrap_or(def[2]),
        ],
        _ => def,
    }
}

/// `[r,g,b]` or `[r,g,b,a]` in 0-1 (any component >1 switches the whole tuple to 0-255)
/// or a CSS color string. Anything else falls back to `def`.
fn color_of(v: Option<&serde_json::Value>, def: [f32; 4]) -> [f32; 4] {
    match v {
        Some(serde_json::Value::Array(a)) if a.len() == 3 || a.len() == 4 => {
            let mut c = [
                num(&a[0]).unwrap_or(def[0]),
                num(&a[1]).unwrap_or(def[1]),
                num(&a[2]).unwrap_or(def[2]),
                a.get(3).and_then(num).unwrap_or(def[3]),
            ];
            if c.iter().any(|x| *x > 1.0) {
                for x in &mut c {
                    *x = (*x / 255.0).clamp(0.0, 1.0);
                }
            } else {
                for x in &mut c {
                    *x = x.clamp(0.0, 1.0);
                }
            }
            c
        }
        Some(serde_json::Value::String(s)) => canvas::parse_color(s)
            .map(|c| [c.r, c.g, c.b, c.a])
            .unwrap_or(def),
        _ => def,
    }
}

/// `size` for box/plane/sphere: number, `[s]` or per-axis array.
fn geo_size(v: Option<&serde_json::Value>) -> Vec<f32> {
    match v {
        Some(serde_json::Value::Number(_)) => vec![num(v.unwrap()).unwrap_or(1.0)],
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(num).collect(),
        _ => vec![],
    }
}

fn parse_camera(v: Option<&serde_json::Value>) -> Camera {
    let mut c = Camera::default();
    let Some(o) = v.and_then(|v| v.as_object()) else {
        return c;
    };
    if let Some(f) = o.get("fovY").and_then(num) {
        if f > 1.0 && f < 179.0 {
            c.fov_y = f;
        }
    }
    if let Some(n) = o.get("near").and_then(num) {
        if n > 0.0 {
            c.near = n;
        }
    }
    if let Some(f) = o.get("far").and_then(num) {
        if f > c.near {
            c.far = f;
        }
    }
    c.pos = o.get("position").map(|v| vec3(v, c.pos)).unwrap_or(c.pos);
    c.look_at = o
        .get("lookAt")
        .map(|v| vec3(v, c.look_at))
        .unwrap_or(c.look_at);
    c
}

fn parse_transform(v: Option<&serde_json::Value>) -> Transform {
    let mut t = Transform {
        pos: [0.0, 0.0, 0.0],
        rot_deg: [0.0, 0.0, 0.0],
        scale: [1.0, 1.0, 1.0],
    };
    let Some(o) = v.and_then(|v| v.as_object()) else {
        return t;
    };
    t.pos = o.get("pos").map(|v| vec3(v, t.pos)).unwrap_or(t.pos);
    t.rot_deg = o
        .get("rotEulerDeg")
        .or_else(|| o.get("rot"))
        .map(|v| vec3(v, t.rot_deg))
        .unwrap_or(t.rot_deg);
    t.scale = match o.get("scale") {
        Some(serde_json::Value::Number(_)) => {
            let s = num(o.get("scale").unwrap()).unwrap_or(1.0);
            if s == 0.0 {
                [1.0, 1.0, 1.0]
            } else {
                [s, s, s]
            }
        }
        Some(v) => {
            let s = vec3(v, t.scale);
            if s.iter().all(|x| *x == 0.0) {
                [1.0, 1.0, 1.0]
            } else {
                s
            }
        }
        None => t.scale,
    };
    t
}

fn parse_geo(v: &serde_json::Value) -> Result<Geo, String> {
    let o = v
        .as_object()
        .ok_or_else(|| "NotSupportedError: mesh.geo must be an object".to_string())?;
    let kind = o
        .get("kind")
        .and_then(|k| k.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let size = geo_size(o.get("size"));
    let at = |i: usize, def: f32| size.get(i).copied().filter(|v| *v > 0.0).unwrap_or(def);
    match kind.as_str() {
        "box" | "cube" => Ok(Geo::Box([at(0, 1.0), at(1, at(0, 1.0)), at(2, at(0, 1.0))])),
        "plane" | "quad" => Ok(Geo::Plane([at(0, 1.0), at(1, at(0, 1.0))])),
        "sphere" | "ball" => Ok(Geo::Sphere(at(0, 0.5))),
        "tris" | "triangles" => {
            let flat: Vec<f32> = o
                .get("verts")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(num).collect())
                .unwrap_or_default();
            if flat.is_empty() || flat.len() % 9 != 0 {
                return Err("NotSupportedError: tris geo needs verts as a flat [x,y,z,…] array with a multiple of 9 numbers".to_string());
            }
            let pts: Vec<[f32; 3]> = flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            let idx = match o.get("indices").and_then(|v| v.as_array()) {
                Some(a) => {
                    let flat_idx: Vec<u32> = a
                        .iter()
                        .filter_map(|v| v.as_u64().map(|n| n as u32))
                        .collect();
                    if flat_idx.len() % 3 != 0
                        || flat_idx.iter().any(|i| (*i as usize) >= pts.len())
                    {
                        return Err("NotSupportedError: tris indices must be triples into verts"
                            .to_string());
                    }
                    Some(
                        flat_idx
                            .chunks_exact(3)
                            .map(|c| [c[0], c[1], c[2]])
                            .collect(),
                    )
                }
                None => None,
            };
            Ok(Geo::Tris(pts, idx))
        }
        other => Err(format!(
            "NotSupportedError: unsupported geo kind '{other}' (box, plane, sphere, tris)"
        )),
    }
}

fn parse_scene(json: &str) -> Result<SceneFile, String> {
    let v: serde_json::Value = serde_json::from_str(json)
        .map_err(|_| "SyntaxError: scene description is not valid JSON".to_string())?;
    let o = v
        .as_object()
        .ok_or_else(|| "TypeError: scene description must be an object".to_string())?;
    let camera = parse_camera(o.get("camera"));
    let meshes = o
        .get("meshes")
        .and_then(|m| m.as_array())
        .cloned()
        .unwrap_or_default();
    if meshes.len() > 256 {
        return Err("NotSupportedError: too many meshes (max 256)".to_string());
    }
    let mut out = Vec::with_capacity(meshes.len());
    for m in &meshes {
        let mo = m
            .as_object()
            .ok_or_else(|| "TypeError: mesh must be an object".to_string())?;
        let geo = parse_geo(mo.get("geo").unwrap_or(&serde_json::Value::Null))?;
        let mat = Material {
            texture_id: mo
                .get("material")
                .and_then(|m| m.get("textureId"))
                .and_then(|v| v.as_u64())
                .and_then(|id| id.try_into().ok()),
            color: color_of(
                mo.get("material").and_then(|m| m.get("color")),
                [1.0, 1.0, 1.0, 1.0],
            ),
            emissive: mo
                .get("material")
                .and_then(|m| m.get("emissive"))
                .and_then(num)
                .unwrap_or(0.0)
                .clamp(0.0, 1.0),
            cull: match mo
                .get("material")
                .and_then(|m| m.get("cull"))
                .and_then(|v| v.as_str())
            {
                Some("back") => "back".to_string(),
                Some("front") => "front".to_string(),
                _ => "none".to_string(),
            },
        };
        out.push(Mesh {
            geo,
            mat,
            xf: parse_transform(mo.get("transform")),
        });
    }
    let mut dir = [0.4f32, 0.8, 0.6];
    let mut lights: Vec<JLight> = Vec::new();
    if let Some(arr) = o.get("lights").and_then(|l| l.as_array()) {
        for l in arr {
            let kind = l.get("kind").and_then(|v| v.as_str()).unwrap_or("dir");
            let c = color_of(l.get("color"), [1.0, 1.0, 1.0, 1.0]);
            let color = [c[0], c[1], c[2]];
            let intensity = l.get("intensity").and_then(num).unwrap_or(1.0).max(0.0);
            match kind {
                "ambient" => lights.push(JLight::Ambient { color, intensity }),
                "point" => {
                    let pos = l
                        .get("pos")
                        .or_else(|| l.get("position"))
                        .map(|v| vec3(v, [0.0, 0.0, 0.0]))
                        .unwrap_or([0.0, 0.0, 0.0]);
                    let range = l.get("range").and_then(num).unwrap_or(0.0).max(0.0);
                    lights.push(JLight::Point {
                        pos,
                        color,
                        intensity,
                        range,
                    });
                }
                _ => {
                    let d = l
                        .get("dir")
                        .or_else(|| l.get("direction"))
                        .map(|v| vec3(v, dir))
                        .unwrap_or(dir);
                    if d != [0.0, 0.0, 0.0] {
                        dir = d;
                    }
                    lights.push(JLight::Directional {
                        dir: d,
                        color,
                        intensity,
                    });
                }
            }
        }
    }
    if lights.is_empty() {
        lights.push(JLight::Directional {
            dir,
            color: [1.0, 1.0, 1.0],
            intensity: 1.0,
        });
    }
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    if len > 0.0 {
        dir = [dir[0] / len, dir[1] / len, dir[2] / len];
    }
    Ok(SceneFile {
        camera,
        meshes: out,
        light_dir: dir,
        lights,
        background: color_of(
            o.get("background").or_else(|| o.get("clearColor")),
            [0.0, 0.0, 0.0, 0.0],
        ),
    })
}

/// Canonical JSON of a stored scene (for `scene3d_get` / `RendrixScene.getScene`).
fn canonical_json(d: &SceneFile) -> String {
    let meshes: Vec<serde_json::Value> = d
        .meshes
        .iter()
        .map(|m| {
            // The GPU backend uses unit primitives and applies `transform.scale`, while the
            // JS schema carries a per-geometry `size`. Bake size into the scale so both the
            // CPU bitmap rasterizer and the GPU viewport render the same sized object.
            let (kind, extra, size_scale) = match &m.geo {
                Geo::Box(s) => ("box", serde_json::json!({}), *s),
                Geo::Plane(s) => ("plane", serde_json::json!({}), [s[0], s[1], 1.0]),
                Geo::Sphere(r) => ("sphere", serde_json::json!({}), [*r * 2.0, *r * 2.0, *r * 2.0]),
                Geo::Tris(pts, idx) => (
                    "tris",
                    serde_json::json!({
                        "verts": pts.iter().flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<f32>>(),
                        "indices": idx,
                    }),
                    [1.0, 1.0, 1.0],
                ),
            };
            let mut geo = serde_json::Map::new();
            geo.insert("kind".into(), kind.into());
            for (k, v) in extra.as_object().unwrap() {
                geo.insert(k.clone(), v.clone());
            }
            let scale: Vec<f32> =
                m.xf.scale.iter().zip(size_scale).map(|(a, b)| a * b).collect();
            // `emissive` must be a 3-vector: the GPU MatDesc deserializes Vec<f32>, and a
            // JSON number here silently rejected every scene before this fix.
            let emissive = [m.mat.emissive, m.mat.emissive, m.mat.emissive];
            serde_json::json!({
                "geo": geo,
                "material": { "textureId": m.mat.texture_id, "color": m.mat.color, "emissive": emissive, "cull": m.mat.cull },
                "transform": { "pos": m.xf.pos, "rotEulerDeg": m.xf.rot_deg, "scale": scale },
            })
        })
        .collect();
    let lights: Vec<serde_json::Value> = d
        .lights
        .iter()
        .map(|l| match l {
            JLight::Directional {
                dir,
                color,
                intensity,
            } => serde_json::json!({
                "kind": "dir", "dir": dir, "color": color, "intensity": intensity,
            }),
            JLight::Ambient { color, intensity } => serde_json::json!({
                "kind": "ambient", "color": color, "intensity": intensity,
            }),
            JLight::Point {
                pos,
                color,
                intensity,
                range,
            } => serde_json::json!({
                "kind": "point", "pos": pos, "color": color, "intensity": intensity, "range": range,
            }),
        })
        .collect();
    serde_json::json!({
        "camera": {
            "fovY": d.camera.fov_y, "near": d.camera.near, "far": d.camera.far,
            "position": d.camera.pos, "lookAt": d.camera.look_at,
        },
        "meshes": meshes,
        "lights": lights,
        "background": d.background,
    })
    .to_string()
}

// ------------------------------------------------------------------------------------
// CPU rasterizer
// ------------------------------------------------------------------------------------

fn paint_scene(c: &mut canvas::Canvas2D, desc: &SceneFile, w: u32, h: u32) {
    use rendrix_css::Color;
    c.save();
    c.set_transform([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    c.set_alpha(1.0);
    // Scene-owned repaint: start from a clean bitmap every upload (predictable frames).
    c.clear_rect(0.0, 0.0, w as f32, h as f32);
    let bg = desc.background;
    if bg[3] > 0.0 {
        c.set_fill(Paint::Solid(Color::rgba(bg[0], bg[1], bg[2], bg[3])));
        c.fill_rect(0.0, 0.0, w as f32, h as f32);
    }
    if w == 0 || h == 0 || desc.meshes.is_empty() {
        c.restore();
        return;
    }
    let aspect = w as f32 / h as f32;
    let cam = camera_basis(&desc.camera);
    // Collect world-space shaded triangles, then paint far-to-near.
    let mut tris: Vec<ShadedTri> = Vec::new();
    for m in &desc.meshes {
        for t in local_tris(&m.geo) {
            let a = model_point(&m.xf, t[0]);
            let b = model_point(&m.xf, t[1]);
            let c3 = model_point(&m.xf, t[2]);
            let n = model_normal(&m.xf, face_normal(t[0], t[1], t[2]));
            let shade = shade_color(&m.mat, n, desc.light_dir);
            tris.push(ShadedTri {
                w: [a, b, c3],
                color: shade,
            });
        }
    }
    let mut draw: Vec<(f32, [[f32; 2]; 3], [f32; 4])> = Vec::with_capacity(tris.len());
    for t in &tris {
        let mut depth = 0.0;
        let mut pts = [[0.0f32; 2]; 3];
        let mut ok = true;
        for (i, p) in t.w.iter().enumerate() {
            let v = to_view(&cam, *p);
            if v[2] < desc.camera.near.max(0.01) || v[2] > desc.camera.far {
                ok = false;
                break;
            }
            depth += v[2] / 3.0;
            let s = project_point(&desc.camera, &cam, v, w, h, aspect);
            if !s[0].is_finite() || !s[1].is_finite() {
                ok = false;
                break;
            }
            pts[i] = s;
        }
        if !ok {
            continue;
        }
        // Skip degenerates.
        let area = (pts[1][0] - pts[0][0]) * (pts[2][1] - pts[0][1])
            - (pts[2][0] - pts[0][0]) * (pts[1][1] - pts[0][1]);
        if area.abs() < 0.5 {
            continue;
        }
        draw.push((depth, pts, t.color));
    }
    draw.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    for (_, pts, col) in draw {
        c.set_fill(Paint::Solid(Color::rgba(col[0], col[1], col[2], col[3])));
        c.begin_path();
        c.move_to(pts[0][0], pts[0][1]);
        c.line_to(pts[1][0], pts[1][1]);
        c.line_to(pts[2][0], pts[2][1]);
        c.close_path();
        c.fill();
    }
    c.restore();
}

struct ShadedTri {
    w: [[f32; 3]; 3],
    color: [f32; 4],
}

struct CamBasis {
    pos: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    tan_half: f32,
}

fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-9 {
        [0.0, 0.0, 0.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn camera_basis(cam: &Camera) -> CamBasis {
    let fwd = norm3([
        cam.look_at[0] - cam.pos[0],
        cam.look_at[1] - cam.pos[1],
        cam.look_at[2] - cam.pos[2],
    ]);
    let fwd = if fwd == [0.0, 0.0, 0.0] {
        [0.0, 0.0, -1.0]
    } else {
        fwd
    };
    let up_hint = if fwd[1].abs() > 0.999 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let right = norm3(cross(fwd, up_hint));
    let up = cross(right, fwd);
    CamBasis {
        pos: cam.pos,
        right,
        up,
        fwd,
        tan_half: (cam.fov_y.to_radians() / 2.0).tan().max(1e-4),
    }
}

fn to_view(cam: &CamBasis, p: [f32; 3]) -> [f32; 3] {
    let d = [p[0] - cam.pos[0], p[1] - cam.pos[1], p[2] - cam.pos[2]];
    [dot(d, cam.right), dot(d, cam.up), dot(d, cam.fwd)]
}

fn project_point(
    cam: &Camera,
    basis: &CamBasis,
    v: [f32; 3],
    w: u32,
    h: u32,
    aspect: f32,
) -> [f32; 2] {
    let _ = cam;
    let nx = v[0] / (v[2] * basis.tan_half * aspect);
    let ny = v[1] / (v[2] * basis.tan_half);
    [
        (nx * 0.5 + 0.5) * w as f32,
        (1.0 - (ny * 0.5 + 0.5)) * h as f32,
    ]
}

fn rot_matrix_xyz(deg: [f32; 3]) -> [[f32; 3]; 3] {
    // R = Rx * Ry * Rz (extrinsic X, then Y, then Z): applied to column vectors, Z first.
    let (x, y, z) = (
        deg[0].to_radians(),
        deg[1].to_radians(),
        deg[2].to_radians(),
    );
    let (cx, sx) = (x.cos(), x.sin());
    let (cy, sy) = (y.cos(), y.sin());
    let (cz, sz) = (z.cos(), z.sin());
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    mat_mul(mat_mul(rx, ry), rz)
}

fn mat_mul(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut o = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            o[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    o
}

fn mat_vec(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn model_point(t: &Transform, p: [f32; 3]) -> [f32; 3] {
    let s = [p[0] * t.scale[0], p[1] * t.scale[1], p[2] * t.scale[2]];
    let r = mat_vec(rot_matrix_xyz(t.rot_deg), s);
    [r[0] + t.pos[0], r[1] + t.pos[1], r[2] + t.pos[2]]
}

fn model_normal(t: &Transform, n: [f32; 3]) -> [f32; 3] {
    // Rotation only (non-uniform scale skew is ignored in v1 — documented).
    norm3(mat_vec(rot_matrix_xyz(t.rot_deg), n))
}

fn face_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    norm3(cross(
        [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
        [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
    ))
}

fn shade_color(mat: &Material, n: [f32; 3], light: [f32; 3]) -> [f32; 4] {
    let diff = dot(n, light).max(0.0);
    let k = (0.35 + 0.65 * diff + mat.emissive).min(1.5);
    [
        (mat.color[0] * k).clamp(0.0, 1.0),
        (mat.color[1] * k).clamp(0.0, 1.0),
        (mat.color[2] * k).clamp(0.0, 1.0),
        mat.color[3].clamp(0.0, 1.0),
    ]
}

fn local_tris(geo: &Geo) -> Vec<[[f32; 3]; 3]> {
    match geo {
        Geo::Box([sx, sy, sz]) => {
            let (x, y, z) = (sx / 2.0, sy / 2.0, sz / 2.0);
            let v = [
                [-x, -y, -z],
                [x, -y, -z],
                [x, y, -z],
                [-x, y, -z],
                [-x, -y, z],
                [x, -y, z],
                [x, y, z],
                [-x, y, z],
            ];
            // Outward-wound quads: front(+z), back(−z), right(+x), left(−x), top(+y), bottom(−y).
            let quads = [
                [4, 5, 6, 7],
                [1, 0, 3, 2],
                [5, 1, 2, 6],
                [0, 4, 7, 3],
                [7, 6, 2, 3],
                [0, 1, 5, 4],
            ];
            quads
                .iter()
                .flat_map(|q| [[v[q[0]], v[q[1]], v[q[2]]], [v[q[0]], v[q[2]], v[q[3]]]])
                .collect()
        }
        Geo::Plane([w, h]) => {
            let (x, y) = (w / 2.0, h / 2.0);
            vec![
                [[-x, -y, 0.0], [x, -y, 0.0], [x, y, 0.0]],
                [[-x, -y, 0.0], [x, y, 0.0], [-x, y, 0.0]],
            ]
        }
        Geo::Sphere(r) => {
            let (lat, lon) = (10usize, 14usize);
            let pt = |i: usize, j: usize| {
                let theta = std::f32::consts::PI * i as f32 / lat as f32;
                let phi = 2.0 * std::f32::consts::PI * j as f32 / lon as f32;
                [
                    r * theta.sin() * phi.cos(),
                    r * theta.cos(),
                    r * theta.sin() * phi.sin(),
                ]
            };
            let mut out = Vec::new();
            for i in 0..lat {
                for j in 0..lon {
                    let j1 = (j + 1) % lon;
                    out.push([pt(i, j), pt(i + 1, j), pt(i + 1, j1)]);
                    out.push([pt(i, j), pt(i + 1, j1), pt(i, j1)]);
                }
            }
            out
        }
        Geo::Tris(pts, idx) => match idx {
            Some(idx) => idx
                .iter()
                .map(|t| [pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]])
                .collect(),
            None => pts.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(json: &str) -> SceneFile {
        parse_scene(json).expect("valid scene")
    }

    #[test]
    fn box_scene_parses_with_defaults() {
        let d = scene(
            r#"{"camera": {"fovY": 45, "position": [0,0,6], "lookAt": [0,0,0]},
                 "meshes": [{"geo": {"kind": "box", "size": [2,2,2]},
                             "material": {"color": [255,0,0,255]},
                             "transform": {"rotEulerDeg": [30,30,0]}}]}"#,
        );
        assert_eq!(d.meshes.len(), 1);
        assert_eq!(d.meshes[0].mat.color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(d.camera.pos, [0.0, 0.0, 6.0]);
        assert_eq!(d.camera.near, 0.1, "default near survives");
    }

    #[test]
    fn unknown_geo_kind_is_a_notsupported_error() {
        let e = parse_scene(r#"{"meshes": [{"geo": {"kind": "torus"}}]}"#).unwrap_err();
        assert!(e.starts_with("NotSupportedError"), "{e}");
    }

    #[test]
    fn bad_tris_verts_are_rejected() {
        let e =
            parse_scene(r#"{"meshes": [{"geo": {"kind": "tris", "verts": [0,1]}}]}"#).unwrap_err();
        assert!(e.starts_with("NotSupportedError"), "{e}");
        // Indexed form works.
        let d = scene(
            r#"{"meshes": [{"geo": {"kind": "tris",
                 "verts": [0,0,0, 1,0,0, 0,1,0], "indices": [0,1,2]}}]}"#,
        );
        assert_eq!(local_tris(&d.meshes[0].geo).len(), 1);
    }

    #[test]
    fn css_colors_and_255_tuples_work() {
        let d = scene(r#"{"meshes": [{"geo": {"kind": "plane"}, "material": {"color": "red"}}]}"#);
        assert_eq!(d.meshes[0].mat.color, [1.0, 0.0, 0.0, 1.0]);
        let d =
            scene(r#"{"meshes": [{"geo": {"kind": "plane"}, "material": {"color": [0,128,0]}}]}"#);
        let g = d.meshes[0].mat.color[1];
        assert!((g - 128.0 / 255.0).abs() < 1e-6, "{g}");
    }

    #[test]
    fn box_projects_to_screen_center() {
        let d = scene(
            r#"{"camera": {"position": [0,0,6], "lookAt": [0,0,0]},
                 "meshes": [{"geo": {"kind": "box", "size": [2,2,2]}}]}"#,
        );
        let cam = camera_basis(&d.camera);
        // The box center (origin) is straight ahead: NDC (0,0), screen center of 200x100.
        let v = to_view(&cam, [0.0, 0.0, 0.0]);
        assert!((v[2] - 6.0).abs() < 1e-5, "{v:?}");
        let s = project_point(&d.camera, &cam, v, 200, 100, 2.0);
        assert!(
            (s[0] - 100.0).abs() < 1e-3 && (s[1] - 50.0).abs() < 1e-3,
            "{s:?}"
        );
    }
}
