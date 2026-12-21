//! CPU-side 3D scene store + the JSON contract used by script.
//!
//! A scene is keyed by a `u64` scene id (the DOM `NodeId` of the `<canvas data-3d>`
//! or `<rendrix-scene>` element that hosts it). Script (via the JS-side agent) calls
//! [`SceneStore::upsert_json`] / [`SceneStore::remove`]; the renderer reads scenes back when it composites
//! [`SceneDraw`] viewports from the display list.
//!
//! ## JSON contract (v1)
//!
//! ```json
//! {
//!   "camera": { "fovY": 60.0, "near": 0.1, "far": 100.0,
//!               "position": [0, 0, 5], "lookAt": [0, 0, 0] },
//!   "meshes": [ {
//!       "geo": { "kind": "box" },
//!       "material": { "color": [1, 0, 0, 1], "metal": 0.0, "rough": 0.8,
//!                     "emissive": [0, 0, 0] },
//!       "transform": { "pos": [0, 0, 0], "rotEulerDeg": [0, 30, 0], "scale": [1, 1, 1] }
//!   } ],
//!   "lights": [ { "kind": "dir", "dir": [0.4, -1, 0.6],
//!                 "color": [1, 1, 1], "intensity": 1.0 },
//!               { "kind": "ambient", "color": [1, 1, 1], "intensity": 0.35 } ]
//! }
//! ```
//!
//! * `camera.*` all have defaults (`fovY` 60, `near` 0.1, `far` 100,
//!   `position` [0,0,5], `lookAt` [0,0,0]); world up is fixed at +Y.
//! * `geo.kind` is one of `"box"` | `"plane"` | `"sphere"` | `"tris"`.
//!   Procedural geometry only in v1: unit box (side 1, centred on the origin),
//!   a 1x1 ground plane in XZ facing +Y, and a low-poly UV sphere (radius 0.5).
//!   `"tris"` takes raw triangle soup: `"verts"` (flat `[x,y,z, ...]`, required),
//!   optional `"normals"` (same layout; smooth normals are derived when omitted),
//!   optional `"indices"` (sequential when omitted).
//! * `material` defaults: white, `metal` 0, `rough` 0.8, no emissive.
//!   `color` accepts `[r,g,b]` or `[r,g,b,a]` in 0..1. `texture_id` is parsed and
//!   stored but **ignored by the v1 renderer** (see deferred work below).
//! * `transform` defaults to identity. `scale` accepts a scalar or `[x,y,z]`.
//!   Model matrix order: `M = T(pos) * Ry(yaw) * Rx(pitch) * Rz(roll) * S(scale)`.
//! * `lights` defaults to one directional + one ambient light when omitted or empty.
//!   Only the **first** directional light and the **sum** of ambient lights drive the
//!   v1 shader; extras are parsed, stored, and ignored.
//!
//! ## Extension points (deferred: shadows, glTF, PBR textures)
//!
//! * glTF loading: parse into [`Geometry::Tris`] (positions + indices; derive normals
//!   with [`derive_smooth_normals`]) and [`Scene::from_json`]-style materials. No
//!   loader ships in v1 on purpose: the whole pipeline below the JSON boundary already
//!   speaks indexed triangles.
//! * PBR textures: [`Material::texture_id`] is reserved for a GPU image handle;
//!   the shader's `params.w` channel is free for a "has texture" flag.
//! * Shadows: the forward pass has no shadow map; add a depth-only pass + sampler.

use glam::{EulerRot, Mat4, Vec3, Vec4};
use std::collections::HashMap;
use std::sync::Arc;

/// Scene id = the hosting element's DOM `NodeId`.
pub type SceneId = u64;

/// Right-handed, Y-up world. Camera looks down -Z in view space (glam/wgpu convention).
#[derive(Debug, Clone)]
pub struct Camera {
    pub fov_y_deg: f32,
    pub near: f32,
    pub far: f32,
    pub position: Vec3,
    pub target: Vec3,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { fov_y_deg: 60.0, near: 0.1, far: 100.0, position: Vec3::new(0.0, 0.0, 5.0), target: Vec3::ZERO }
    }
}

impl Camera {
    /// `proj * view` for a viewport with `width/height` aspect. Uses the wgpu NDC
    /// convention (Z in [0,1], Y-up); aspect is guarded against degenerate rects.
    pub fn view_proj(&self, width: f32, height: f32) -> Mat4 {
        let aspect = if height.abs() < 1e-6 { 1.0 } else { (width / height).max(1e-6) };
        let proj = glam::camera::rh::proj::directx::perspective(self.fov_y_deg.to_radians(), aspect, self.near, self.far);
        let view = glam::camera::rh::view::look_at_mat4(self.position, self.target, Vec3::Y);
        proj * view
    }
}

/// One vertex of CPU-side geometry: position + normal.
#[derive(Debug, Clone, Copy, Default)]
pub struct Vertex3 {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    /// Texture coordinates; procedural shapes map 0..1, triangle soup uses a planar
    /// X/Y projection unless explicit UVs are supplied.
    pub uv: [f32; 2],
}

/// Geometry kinds. Only procedural shapes + raw triangles in v1 (no glTF loader).
#[derive(Debug, Clone)]
pub enum Geometry {
    Box,
    Plane,
    Sphere,
    Tris { verts: Vec<Vertex3>, indices: Vec<u32> },
}

impl Geometry {
    /// Local-space bounding sphere (centre, radius) for frustum culling.
    pub fn bounds(&self) -> ([f32; 3], f32) {
        match self {
            Geometry::Box => ([0.0; 3], 0.8660255),
            Geometry::Plane => ([0.0; 3], std::f32::consts::FRAC_1_SQRT_2),
            Geometry::Sphere => ([0.0; 3], 0.5),
            Geometry::Tris { verts, .. } => bound_verts(verts),
        }
    }
}

fn bound_verts(verts: &[Vertex3]) -> ([f32; 3], f32) {
    if verts.is_empty() {
        return ([0.0; 3], 0.0);
    }
    let mut min = verts[0].pos;
    let mut max = verts[0].pos;
    for v in &verts[1..] {
        for i in 0..3 {
            min[i] = min[i].min(v.pos[i]);
            max[i] = max[i].max(v.pos[i]);
        }
    }
    let c = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0, (min[2] + max[2]) / 2.0];
    let r = verts.iter().map(|v| dist3(v.pos, c)).fold(0.0f32, f32::max);
    (c, r)
}

fn dist3(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Which faces the GPU pipeline should cull. `None` is the v1 default because raw
/// triangle soup has no enforced winding convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaceCull {
    None,
    Back,
    Front,
}

/// Surface response. `texture_id` is stored for a future textured-PBR pass and
/// ignored by the v1 forward renderer.
#[derive(Debug, Clone)]
pub struct Material {
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub texture_id: Option<u32>,
    pub cull: FaceCull,
}

impl Default for Material {
    fn default() -> Self {
        Material {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 0.0,
            roughness: 0.8,
            emissive: [0.0; 3],
            texture_id: None,
            cull: FaceCull::None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Mesh {
    pub geometry: Geometry,
    pub material: Material,
    /// World matrix for the single-copy case; build with [`mat4_from_trs`].
    pub transform: Mat4,
    /// When non-empty, the world matrix of each copy of the same geometry. The GPU renderer
    /// draws every copy from one instance buffer in a single draw call; the CPU rasterizer
    /// draws them like ordinary meshes.
    pub instances: Vec<Mat4>,
    /// Local-space bounding sphere, derived from the geometry at parse time.
    pub bounds: ([f32; 3], f32),
}

impl Mesh {
    /// Every world matrix this mesh draws with: the single `transform`, or the instance list.
    pub fn world_matrices(&self) -> std::borrow::Cow<'_, [Mat4]> {
        if self.instances.is_empty() {
            std::borrow::Cow::Owned(vec![self.transform])
        } else {
            std::borrow::Cow::Borrowed(&self.instances)
        }
    }

    /// World-space bounding sphere around every copy: centres transformed, radius grown by the
    /// largest basis-vector length (exact for uniform scale, conservative otherwise). One test
    /// culls or keeps the whole instanced batch.
    pub fn world_sphere(&self) -> ([f32; 3], f32) {
        let matrices = self.world_matrices();
        let (mut centre, mut radius) = (Vec3::ZERO, 0.0f32);
        for (i, m) in matrices.iter().enumerate() {
            let c = m.transform_point3(Vec3::from(self.bounds.0));
            let r = self.bounds.1 * m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length()).max(1e-9);
            if i == 0 {
                (centre, radius) = (c, r);
                continue;
            }
            let d = c.distance(centre);
            if d + r > radius {
                if d + radius > r {
                    let grown = (radius + d + r) * 0.5;
                    centre = centre + (c - centre) * ((d + r - grown) / d.max(1e-6));
                    radius = grown;
                } else {
                    (centre, radius) = (c, r);
                }
            }
        }
        ([centre.x, centre.y, centre.z], radius)
    }
}

/// Shadow-map settings for a scene. Off by default: a shadow changes how a scene looks, so
/// existing scenes opt in with `"shadows": true`.
#[derive(Debug, Clone, Copy)]
pub struct ShadowSettings {
    pub enabled: bool,
    /// Edge length of the directional depth map. Point lights use a cube map with a quarter of
    /// this per face, so the six faces cost about one and a half directional maps.
    pub map_size: u32,
    /// Depth-comparison bias; the shader also offsets along the normal by one shadow texel.
    pub bias: f32,
    /// Whether the first point light casts a cube-map shadow.
    pub point: bool,
}

impl Default for ShadowSettings {
    fn default() -> Self {
        ShadowSettings { enabled: false, map_size: 2048, bias: 0.0015, point: true }
    }
}

/// Lights retained by the scene. All directional/point lights shade; ambient sums.
#[derive(Debug, Clone)]
pub enum Light {
    /// `dir` is the direction light travels (like the CSS/sample convention here).
    Directional { dir: Vec3, color: [f32; 3], intensity: f32 },
    Ambient { color: [f32; 3], intensity: f32 },
    /// `pos` is the light position; `range` <= 0 means no distance attenuation.
    Point { pos: Vec3, color: [f32; 3], intensity: f32, range: f32 },
}

/// Fixed capacities of the per-frame light arrays in the GPU uniform block. Lights
/// beyond these limits are ignored (parsed but not shaded), keeping the slot stride fixed.
pub const MAX_DIR_LIGHTS: usize = 4;
pub const MAX_POINT_LIGHTS: usize = 4;

/// Packed lighting for the GPU's per-scene uniform block.
#[derive(Debug, Clone, Copy)]
pub struct Lighting {
    /// xyz = normalized travel direction, w = intensity.
    pub dir: [[f32; 4]; MAX_DIR_LIGHTS],
    /// rgb = color, a unused.
    pub dir_color: [[f32; 4]; MAX_DIR_LIGHTS],
    pub dir_count: u32,
    /// xyz = position, w = range (<= 0 = infinite).
    pub point: [[f32; 4]; MAX_POINT_LIGHTS],
    /// rgb = color, a = intensity.
    pub point_color: [[f32; 4]; MAX_POINT_LIGHTS],
    pub point_count: u32,
    pub ambient: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub camera: Camera,
    pub meshes: Vec<Mesh>,
    pub lights: Vec<Light>,
    pub shadows: ShadowSettings,
    /// Bumped on every upsert; the renderer keys its GPU mesh cache on it.
    pub revision: u64,
}

impl Scene {
    /// First directional light, else a fixed frustration-free default.
    pub fn key_light(&self) -> (Vec3, [f32; 3]) {
        for l in &self.lights {
            if let Light::Directional { dir, color, intensity } = l {
                let d = if dir.length_squared() > 1e-12 { dir.normalize() } else { Vec3::new(0.35, -0.7, -0.9).normalize() };
                return (d, [color[0] * intensity, color[1] * intensity, color[2] * intensity]);
            }
        }
        (Vec3::new(0.35, -0.7, -0.9).normalize(), [1.0, 1.0, 1.0])
    }

    /// Sum of ambient lights, else a fixed default so unlit scenes stay readable.
    pub fn ambient(&self) -> [f32; 3] {
        let mut acc = [0.0f32; 3];
        let mut any = false;
        for l in &self.lights {
            if let Light::Ambient { color, intensity } = l {
                any = true;
                for i in 0..3 {
                    acc[i] += color[i] * intensity;
                }
            }
        }
        if any { acc } else { [0.35, 0.35, 0.35] }
    }

    /// Pack every directional and point light into fixed-size arrays for the GPU frame
    /// block. Extra lights beyond the shader capacities are ignored, not an error.
    pub fn lighting(&self) -> Lighting {
        let mut out = Lighting {
            dir: [[0.0; 4]; MAX_DIR_LIGHTS],
            dir_color: [[0.0; 4]; MAX_DIR_LIGHTS],
            dir_count: 0,
            point: [[0.0; 4]; MAX_POINT_LIGHTS],
            point_color: [[0.0; 4]; MAX_POINT_LIGHTS],
            point_count: 0,
            ambient: self.ambient(),
        };
        for l in &self.lights {
            match l {
                Light::Directional { dir, color, intensity } => {
                    if (out.dir_count as usize) >= MAX_DIR_LIGHTS {
                        continue;
                    }
                    let d = if dir.length_squared() > 1e-12 { dir.normalize() } else { Vec3::new(0.35, -0.7, -0.9).normalize() };
                    let i = out.dir_count as usize;
                    out.dir[i] = [d.x, d.y, d.z, *intensity];
                    out.dir_color[i] = [color[0], color[1], color[2], 0.0];
                    out.dir_count += 1;
                }
                Light::Point { pos, color, intensity, range } => {
                    if (out.point_count as usize) >= MAX_POINT_LIGHTS {
                        continue;
                    }
                    let i = out.point_count as usize;
                    out.point[i] = [pos.x, pos.y, pos.z, *range];
                    out.point_color[i] = [color[0], color[1], color[2], *intensity];
                    out.point_count += 1;
                }
                Light::Ambient { .. } => {}
            }
        }
        // If the desc named no directional light, keep the previous default so scenes
        // with only point/ambient lights are still readable.
        if out.dir_count == 0 {
            let d = Vec3::new(0.35, -0.7, -0.9).normalize();
            out.dir[0] = [d.x, d.y, d.z, 1.0];
            out.dir_color[0] = [1.0, 1.0, 1.0, 0.0];
            out.dir_count = 1;
        }
        out
    }

    /// Indices of meshes whose world sphere intersects the view frustum.
    pub fn visible_meshes(&self, view_proj: &Mat4) -> Vec<usize> {
        let planes = frustum_planes(view_proj);
        self.meshes
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                let (c, r) = m.world_sphere();
                sphere_visible(&planes, Vec3::from(c), r)
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// `M = T(pos) * Ry(yaw) * Rx(pitch) * Rz(roll) * S(scale)`, angles in degrees.
pub fn mat4_from_trs(pos: [f32; 3], euler_deg: [f32; 3], scale: [f32; 3]) -> Mat4 {
    let t = Mat4::from_translation(Vec3::from(pos));
    let r = Mat4::from_euler(
        EulerRot::YXZ,
        euler_deg[1].to_radians(),
        euler_deg[0].to_radians(),
        euler_deg[2].to_radians(),
    );
    let s = Mat4::from_scale(Vec3::from(scale));
    t * r * s
}

/// Six inward-facing frustum planes (normal + distance) for NDC x/y in [-1,1], z in [0,1].
pub fn frustum_planes(vp: &Mat4) -> [Vec4; 6] {
    // Rows of the column-major matrix.
    let row = |i: usize| Vec4::new(vp.x_axis[i], vp.y_axis[i], vp.z_axis[i], vp.w_axis[i]);
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let norm = |mut p: Vec4| {
        let l = p.truncate().length().max(1e-9);
        p /= l;
        p
    };
    [
        norm(r3 + r0), // left
        norm(r3 - r0), // right
        norm(r3 + r1), // bottom
        norm(r3 - r1), // top
        norm(r2),      // near (z >= 0)
        norm(r3 - r2), // far  (z <= w)
    ]
}

/// True when the sphere is (at least partly) inside every frustum plane.
pub fn sphere_visible(planes: &[Vec4; 6], center: Vec3, radius: f32) -> bool {
    planes.iter().all(|p| p.truncate().dot(center) + p.w >= -radius)
}

// -------------------------------------------------------------------------------------------
// Shadow views
// -------------------------------------------------------------------------------------------

/// Sphere around every mesh in the scene: centre and radius. Empty scenes return a small sphere
/// at the origin so the shadow projection never degenerates.
pub fn scene_sphere(meshes: &[Mesh]) -> (Vec3, f32) {
    let (mut centre, mut radius) = (Vec3::ZERO, 0.0f32);
    for (i, m) in meshes.iter().enumerate() {
        let (c, r) = m.world_sphere();
        let c = Vec3::from(c);
        if i == 0 {
            (centre, radius) = (c, r);
            continue;
        }
        let d = c.distance(centre);
        if d + r > radius {
            if d + radius > r {
                let grown = (radius + d + r) * 0.5;
                centre = centre + (c - centre) * ((d + r - grown) / d.max(1e-6));
                radius = grown;
            } else {
                (centre, radius) = (c, r);
            }
        }
    }
    (centre, radius.max(1.0))
}

/// An up vector that is never parallel to `dir`, so the light view is well defined for a light
/// pointing straight up or down.
fn shadow_up(dir: Vec3) -> Vec3 {
    if dir.y.abs() > 0.99 {
        Vec3::Z
    } else {
        Vec3::Y
    }
}

/// Directional shadow map view-projection: an orthographic box around the scene, looking along
/// the light's travel direction.
///
/// One cascade, fitted to the whole scene rather than the camera frustum: the texel size in world
/// units is `2 * radius / map_size`, so a 2048 map over a 10-unit scene resolves ~1 cm. Accuracy
/// degrades linearly with scene size, and there is no cascade split — that is the honest limit.
pub fn directional_shadow_vp(centre: Vec3, radius: f32, travel_dir: Vec3) -> Mat4 {
    let r = radius.max(0.05);
    let dir = if travel_dir.length_squared() > 1e-12 { travel_dir.normalize() } else { Vec3::new(0.35, -0.7, -0.9).normalize() };
    let eye = centre - dir * (r * 2.0);
    let view = glam::camera::rh::view::look_at_mat4(eye, centre, shadow_up(dir));
    let proj = glam::camera::rh::proj::directx::orthographic(-r, r, -r, r, 0.01, r * 4.0);
    proj * view
}

/// The six 90° view-projections of a point light's cube-map shadow, in the cube-face order
/// `[+X, -X, +Y, -Y, +Z, -Z]`. `range` sets the far plane.
pub fn point_shadow_vps(pos: Vec3, range: f32) -> [Mat4; 6] {
    let far = range.max(1.0);
    let near = (far * 0.01).max(0.01);
    let proj = glam::camera::rh::proj::directx::perspective(90f32.to_radians(), 1.0, near, far);
    let faces: [(Vec3, Vec3); 6] = [
        (Vec3::X, Vec3::NEG_Y),
        (Vec3::NEG_X, Vec3::NEG_Y),
        (Vec3::Y, Vec3::Z),
        (Vec3::NEG_Y, Vec3::NEG_Z),
        (Vec3::Z, Vec3::NEG_Y),
        (Vec3::NEG_Z, Vec3::NEG_Y),
    ];
    faces.map(|(forward, up)| proj * glam::camera::rh::view::look_at_mat4(pos, pos + forward, up))
}

#[cfg(test)]
mod shadow_view_tests {
    use super::*;

    #[test]
    fn the_directional_shadow_map_contains_the_scene() {
        let centre = Vec3::new(0.0, 1.0, 0.0);
        let vp = directional_shadow_vp(centre, 3.0, Vec3::new(0.3, -1.0, 0.2));
        let ndc = vp * centre.extend(1.0);
        assert!(ndc.x.abs() < 0.05 && ndc.y.abs() < 0.05, "scene centre maps near the map centre: {ndc:?}");
        assert!(ndc.z > 0.0 && ndc.z < 1.0, "scene centre is inside the depth range: {ndc:?}");
        // A caster two radii above the centre and towards the light still lands on the map.
        let caster = centre - Vec3::new(0.3, -1.0, 0.2).normalize() * 1.5;
        let ndc = vp * caster.extend(1.0);
        assert!(ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && ndc.z > 0.0 && ndc.z < 1.0, "caster outside the map: {ndc:?}");
    }

    #[test]
    fn point_shadow_faces_cover_every_direction() {
        let pos = Vec3::new(1.0, 2.0, 3.0);
        for (i, vp) in point_shadow_vps(pos, 20.0).iter().enumerate() {
            let forward = [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z][i];
            let ndc = *vp * (pos + forward * 5.0).extend(1.0);
            assert!(ndc.w > 0.0, "face {i} points away from its sample");
            assert!(ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0, "face {i} sample outside the cube face: {ndc:?}");
        }
    }

    #[test]
    fn instances_are_parsed_and_culled_as_one_batch() {
        let scene = Scene::from_json(
            r#"{"meshes":[{"geo":{"kind":"box"},
                 "instances":[
                   {"pos":[0,0,0]},{"pos":[2,0,0]},{"pos":[-2,0,0],"scale":0.5}
                 ]}]}"#,
        )
        .unwrap();
        let mesh = &scene.meshes[0];
        assert_eq!(mesh.world_matrices().len(), 3);
        let (centre, radius) = mesh.world_sphere();
        assert!(radius >= 2.0 && radius <= 3.2, "batch sphere has a sane radius, got {radius}");
        // Every copy must be inside the one sphere used for culling.
        for (i, m) in mesh.world_matrices().iter().enumerate() {
            let c = m.transform_point3(Vec3::from(mesh.bounds.0));
            let r = mesh.bounds.1 * m.x_axis.truncate().length().max(m.y_axis.truncate().length()).max(m.z_axis.truncate().length());
            let d = c.distance(Vec3::from(centre));
            assert!(d + r <= radius + 1e-4, "instance {i} escapes the batch sphere: {d} + {r} > {radius}");
        }
    }

    #[test]
    fn shadow_settings_parse_in_both_forms() {
        assert!(!Scene::from_json("{}").unwrap().shadows.enabled);
        assert!(Scene::from_json(r#"{"shadows":true}"#).unwrap().shadows.enabled);
        let s = Scene::from_json(r#"{"shadows":{"enabled":true,"mapSize":1000,"bias":0.01}}"#).unwrap();
        assert!(s.shadows.enabled);
        assert_eq!(s.shadows.map_size, 1024, "map sizes round up to a power of two");
        assert_eq!(s.shadows.bias, 0.01);
        assert!(Scene::from_json(r#"{"shadows":{"mapSize":4}}"#).is_err());
    }
}

// -------------------------------------------------------------------------------------------
// Procedural geometry
// -------------------------------------------------------------------------------------------

/// Unit box, side 1 centred on the origin, with per-face normals (24 verts).
pub fn build_box() -> (Vec<Vertex3>, Vec<u32>) {
    // (face normal, 4 corners CCW from outside)
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        ([1.0, 0.0, 0.0], [[0.5, -0.5, -0.5], [0.5, -0.5, 0.5], [0.5, 0.5, 0.5], [0.5, 0.5, -0.5]]),
        ([-1.0, 0.0, 0.0], [[-0.5, -0.5, 0.5], [-0.5, -0.5, -0.5], [-0.5, 0.5, -0.5], [-0.5, 0.5, 0.5]]),
        ([0.0, 1.0, 0.0], [[-0.5, 0.5, -0.5], [0.5, 0.5, -0.5], [0.5, 0.5, 0.5], [-0.5, 0.5, 0.5]]),
        ([0.0, -1.0, 0.0], [[-0.5, -0.5, 0.5], [0.5, -0.5, 0.5], [0.5, -0.5, -0.5], [-0.5, -0.5, -0.5]]),
        ([0.0, 0.0, 1.0], [[-0.5, -0.5, 0.5], [-0.5, 0.5, 0.5], [0.5, 0.5, 0.5], [0.5, -0.5, 0.5]]),
        ([0.0, 0.0, -1.0], [[0.5, -0.5, -0.5], [0.5, 0.5, -0.5], [-0.5, 0.5, -0.5], [-0.5, -0.5, -0.5]]),
    ];
    let mut verts = Vec::with_capacity(24);
    let mut idx = Vec::with_capacity(36);
    let face_uv = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    for (n, corners) in faces {
        let base = verts.len() as u32;
        for (i, p) in corners.into_iter().enumerate() {
            verts.push(Vertex3 { pos: p, normal: n, uv: face_uv[i] });
        }
        // Corner lists run CCW seen from outside; keep that winding in the triangles.
        idx.extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
    }
    (verts, idx)
}

/// 1x1 plane in XY facing +Z. Matches the JS/CPU scene schema (the GPU and canvas
/// paths must render the same orientation for the same `plane` desc).
pub fn build_plane() -> (Vec<Vertex3>, Vec<u32>) {
    let verts = vec![
        Vertex3 { pos: [-0.5, -0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 0.0] },
        Vertex3 { pos: [0.5, -0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 0.0] },
        Vertex3 { pos: [0.5, 0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 1.0] },
        Vertex3 { pos: [-0.5, 0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 1.0] },
    ];
    (verts, vec![0, 1, 2, 0, 2, 3])
}

/// Low-poly UV sphere, radius 0.5 (12 segments x 8 rings), with single-vertex
/// poles fanned (no degenerate pole-ring triangles).
pub fn build_sphere() -> (Vec<Vertex3>, Vec<u32>) {
    let (segs, rings) = (12usize, 8usize);
    let mut verts: Vec<Vertex3> = Vec::with_capacity(2 + (rings - 1) * segs);
    verts.push(Vertex3 { pos: [0.0, 0.5, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.5, 0.0] });
    for j in 1..rings {
        let theta = std::f32::consts::PI * j as f32 / rings as f32;
        let (st, ct) = (theta.sin(), theta.cos());
        for i in 0..segs {
            let phi = 2.0 * std::f32::consts::PI * i as f32 / segs as f32;
            let (sp, cp) = (phi.sin(), phi.cos());
            let n = [st * cp, ct, st * sp];
            verts.push(Vertex3 { pos: [n[0] * 0.5, n[1] * 0.5, n[2] * 0.5], normal: n, uv: [i as f32 / segs as f32, j as f32 / rings as f32] });
        }
    }
    let bottom = verts.len() as u32;
    verts.push(Vertex3 { pos: [0.0, -0.5, 0.0], normal: [0.0, -1.0, 0.0], uv: [0.5, 1.0] });
    let mut idx: Vec<u32> = Vec::with_capacity((rings - 1) * segs * 6);
    // Top fan (outward = pole, next-phi, phi).
    for i in 0..segs {
        idx.extend_from_slice(&[0, (1 + (i + 1) % segs) as u32, (1 + i) as u32]);
    }
    // Middle bands.
    for j in 1..rings - 1 {
        let (r0, r1) = (1 + (j - 1) * segs, 1 + j * segs);
        for i in 0..segs {
            let i1 = (i + 1) % segs;
            idx.extend_from_slice(&[(r0 + i) as u32, (r0 + i1) as u32, (r1 + i) as u32, (r0 + i1) as u32, (r1 + i1) as u32, (r1 + i) as u32]);
        }
    }
    // Bottom fan (outward = pole, phi, next-phi — the mirror of the top fan).
    let rb = 1 + (rings - 2) * segs;
    for i in 0..segs {
        idx.extend_from_slice(&[bottom, (rb + i) as u32, (rb + (i + 1) % segs) as u32]);
    }
    (verts, idx)
}

/// Area-weighted smooth normals, matching vertex count of `positions`.
pub fn derive_smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut acc = vec![[0.0f32; 3]; positions.len()];
    for tri in indices.chunks_exact(3) {
        let (a, b, c) = (positions[tri[0] as usize], positions[tri[1] as usize], positions[tri[2] as usize]);
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        for k in tri {
            for i in 0..3 {
                acc[*k as usize][i] += n[i];
            }
        }
    }
    acc.into_iter()
        .map(|n| {
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if l > 1e-12 { [n[0] / l, n[1] / l, n[2] / l] } else { [0.0, 1.0, 0.0] }
        })
        .collect()
}

// -------------------------------------------------------------------------------------------
// JSON parsing with validation
// -------------------------------------------------------------------------------------------

use serde::Deserialize;

#[derive(Debug, Deserialize, Default)]
struct Desc {
    #[serde(default)]
    camera: CameraDesc,
    #[serde(default)]
    meshes: Vec<MeshDesc>,
    #[serde(default)]
    lights: Vec<LightDesc>,
    #[serde(default)]
    shadows: ShadowsDesc,
}

/// `"shadows": true` or `{ "enabled": true, "mapSize": 2048, "bias": 0.0015, "point": true }`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ShadowsDesc {
    Flag(bool),
    Config {
        #[serde(default = "d_true")]
        enabled: bool,
        #[serde(rename = "mapSize", default = "d_map_size")]
        map_size: u32,
        #[serde(default = "d_bias")]
        bias: f32,
        #[serde(default = "d_true")]
        point: bool,
    },
}

impl Default for ShadowsDesc {
    fn default() -> Self {
        ShadowsDesc::Config { enabled: false, map_size: d_map_size(), bias: d_bias(), point: true }
    }
}

fn d_true() -> bool {
    true
}
fn d_map_size() -> u32 {
    2048
}
fn d_bias() -> f32 {
    0.0015
}

#[derive(Debug, Deserialize)]
struct CameraDesc {
    #[serde(rename = "fovY", default = "d_fov")]
    fov_y: f32,
    #[serde(default = "d_near")]
    near: f32,
    #[serde(default = "d_far")]
    far: f32,
    #[serde(default = "d_cam_pos")]
    position: [f32; 3],
    #[serde(rename = "lookAt", default = "d_target")]
    look_at: [f32; 3],
}

impl Default for CameraDesc {
    fn default() -> Self {
        CameraDesc { fov_y: d_fov(), near: d_near(), far: d_far(), position: d_cam_pos(), look_at: d_target() }
    }
}

fn d_fov() -> f32 {
    60.0
}
fn d_near() -> f32 {
    0.1
}
fn d_far() -> f32 {
    100.0
}
fn d_cam_pos() -> [f32; 3] {
    [0.0, 0.0, 5.0]
}
fn d_target() -> [f32; 3] {
    [0.0, 0.0, 0.0]
}

#[derive(Debug, Deserialize, Default)]
struct MeshDesc {
    #[serde(default)]
    geo: GeoDesc,
    #[serde(default)]
    material: MatDesc,
    #[serde(default)]
    transform: TrDesc,
    /// Extra copies of this geometry, each with its own world transform. Absent or empty draws
    /// the single `transform`.
    #[serde(default)]
    instances: Vec<TrDesc>,
}

#[derive(Debug, Deserialize)]
struct GeoDesc {
    #[serde(default = "d_kind")]
    kind: String,
    #[serde(default)]
    verts: Option<Vec<serde_json::Value>>,
    #[serde(default)]
    normals: Option<Vec<f32>>,
    #[serde(default)]
    indices: Option<Vec<u32>>,
    /// Optional flat `[u,v, …]` pairs; defaults to a planar X/Y projection.
    #[serde(default)]
    uvs: Option<Vec<f32>>,
}

impl Default for GeoDesc {
    fn default() -> Self {
        GeoDesc { kind: d_kind(), verts: None, normals: None, indices: None, uvs: None }
    }
}

fn d_kind() -> String {
    "box".to_string()
}

#[derive(Debug, Deserialize)]
struct MatDesc {
    #[serde(default = "d_color")]
    color: Vec<f32>,
    #[serde(rename = "metal", default)]
    metallic: f32,
    #[serde(rename = "rough", default = "d_rough")]
    roughness: f32,
    #[serde(default = "d_emis")]
    emissive: Vec<f32>,
    #[serde(rename = "textureId", default)]
    texture_id: Option<u32>,
    #[serde(default = "d_cull")]
    cull: String,
}

fn d_cull() -> String {
    "none".to_string()
}

impl Default for MatDesc {
    fn default() -> Self {
        MatDesc { color: d_color(), metallic: 0.0, roughness: d_rough(), emissive: d_emis(), texture_id: None, cull: d_cull() }
    }
}

fn d_color() -> Vec<f32> {
    vec![1.0, 1.0, 1.0, 1.0]
}
fn d_rough() -> f32 {
    0.8
}
fn d_emis() -> Vec<f32> {
    vec![0.0, 0.0, 0.0]
}

#[derive(Debug, Deserialize)]
struct TrDesc {
    #[serde(default = "d_pos")]
    pos: Vec<f32>,
    #[serde(rename = "rotEulerDeg", default = "d_rot")]
    rot: Vec<f32>,
    /// A scalar or `[x, y, z]`, as the contract documents.
    #[serde(default = "d_scl", deserialize_with = "scale_from_json")]
    scale: Vec<f32>,
    /// Column-major 16-float matrix. Takes precedence over pos/rot/scale; glTF import uses it
    /// so a node's full transform (including shear) survives.
    #[serde(default)]
    matrix: Option<Vec<f32>>,
}

impl Default for TrDesc {
    fn default() -> Self {
        TrDesc { pos: d_pos(), rot: d_rot(), scale: d_scl(), matrix: None }
    }
}

fn d_pos() -> Vec<f32> {
    vec![0.0, 0.0, 0.0]
}
fn d_rot() -> Vec<f32> {
    vec![0.0, 0.0, 0.0]
}
fn d_scl() -> Vec<f32> {
    vec![1.0, 1.0, 1.0]
}

fn scale_from_json<'de, D>(deserializer: D) -> Result<Vec<f32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(f32),
        Many(Vec<f32>),
    }
    Ok(match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(v) => vec![v],
        OneOrMany::Many(v) => v,
    })
}

#[derive(Debug, Deserialize)]
struct LightDesc {
    #[serde(default = "d_light_kind")]
    kind: String,
    #[serde(default = "d_dir")]
    dir: Vec<f32>,
    #[serde(default = "d_light_color")]
    color: Vec<f32>,
    #[serde(default = "d_intensity")]
    intensity: f32,
    #[serde(default = "d_light_pos")]
    pos: Vec<f32>,
    #[serde(default = "d_range")]
    range: f32,
}

fn d_light_kind() -> String {
    "dir".to_string()
}
fn d_dir() -> Vec<f32> {
    vec![0.35, -0.7, -0.9]
}
fn d_light_color() -> Vec<f32> {
    vec![1.0, 1.0, 1.0]
}
fn d_intensity() -> f32 {
    1.0
}
fn d_light_pos() -> Vec<f32> {
    vec![0.0, 0.0, 0.0]
}
fn d_range() -> f32 {
    0.0
}

fn f3(name: &str, v: &[f32], what: &str) -> Result<[f32; 3], String> {
    if v.len() != 3 {
        return Err(format!("{name}: {what} must have exactly 3 numbers, got {}", v.len()));
    }
    if v.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: {what} must be finite numbers"));
    }
    Ok([v[0], v[1], v[2]])
}

fn color(name: &str, v: &[f32]) -> Result<[f32; 4], String> {
    if v.len() != 3 && v.len() != 4 {
        return Err(format!("{name}: color must have 3 or 4 numbers, got {}", v.len()));
    }
    if v.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: color must be finite numbers"));
    }
    let cl = |x: f32| x.clamp(0.0, 1.0);
    Ok([cl(v[0]), cl(v[1]), cl(v[2]), if v.len() == 4 { cl(v[3]) } else { 1.0 }])
}

fn emissive(name: &str, v: &[f32]) -> Result<[f32; 3], String> {
    if v.len() != 3 {
        return Err(format!("{name}: emissive must have exactly 3 numbers, got {}", v.len()));
    }
    if v.iter().any(|x| !x.is_finite()) {
        return Err(format!("{name}: emissive must be finite numbers"));
    }
    Ok([v[0].max(0.0), v[1].max(0.0), v[2].max(0.0)])
}

fn scale_vec(v: &[f32]) -> Result<[f32; 3], String> {
    match v.len() {
        1 => Ok([v[0], v[0], v[0]]),
        3 => Ok([v[0], v[1], v[2]]),
        n => Err(format!("transform.scale must have 1 or 3 numbers, got {n}")),
    }
}

impl Scene {
    /// Parse + validate the JSON contract. `revision` is assigned by the store.
    pub fn from_json(json: &str) -> Result<Scene, String> {
        let desc: Desc = serde_json::from_str(json).map_err(|e| format!("scene: invalid JSON: {e}"))?;
        let c = desc.camera;
        if !(c.fov_y > 0.0 && c.fov_y < 180.0) {
            return Err(format!("scene.camera.fovY must be in (0, 180), got {}", c.fov_y));
        }
        if !(c.near > 0.0) {
            return Err(format!("scene.camera.near must be > 0, got {}", c.near));
        }
        if !(c.far > c.near) {
            return Err(format!("scene.camera.far ({}) must exceed near ({})", c.far, c.near));
        }
        for (k, v) in [("position", &c.position), ("lookAt", &c.look_at)] {
            if v.iter().any(|x| !x.is_finite()) {
                return Err(format!("scene.camera.{k} must be finite numbers"));
            }
        }
        let camera =
            Camera { fov_y_deg: c.fov_y, near: c.near, far: c.far, position: Vec3::from(c.position), target: Vec3::from(c.look_at) };

        let mut meshes = Vec::with_capacity(desc.meshes.len());
        for (i, m) in desc.meshes.iter().enumerate() {
            let tag = format!("scene.meshes[{i}]");
            let geometry = match m.geo.kind.as_str() {
                "box" => Geometry::Box,
                "plane" => Geometry::Plane,
                "sphere" => Geometry::Sphere,
                "tris" => {
                    let raw = m.geo.verts.as_ref().ok_or_else(|| format!("{tag}.geo: kind \"tris\" needs \"verts\""))?;
                    // Accept flat [x,y,z, ...] or nested [[x,y,z], ...].
                    let mut positions: Vec<[f32; 3]> = Vec::new();
                    if raw.first().is_some_and(|v| v.is_array()) {
                        for (j, v) in raw.iter().enumerate() {
                            let a = v.as_array().unwrap();
                            if a.len() != 3 || a.iter().any(|x| !x.as_f64().is_some_and(f64::is_finite)) {
                                return Err(format!("{tag}.geo.verts[{j}]: must be [x, y, z] finite numbers"));
                            }
                            positions.push([a[0].as_f64().unwrap() as f32, a[1].as_f64().unwrap() as f32, a[2].as_f64().unwrap() as f32]);
                        }
                    } else {
                        let flat: Vec<f32> = raw
                            .iter()
                            .map(|v| v.as_f64().filter(|x| x.is_finite()).unwrap_or(f64::NAN) as f32)
                            .collect();
                        if flat.iter().any(|x| !x.is_finite()) {
                            return Err(format!("{tag}.geo.verts: must be finite numbers"));
                        }
                        if flat.len() % 3 != 0 {
                            return Err(format!("{tag}.geo.verts: length must be a multiple of 3, got {}", flat.len()));
                        }
                        positions = flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
                    }
                    if positions.len() < 3 {
                        return Err(format!("{tag}.geo.verts: need at least 3 vertices, got {}", positions.len()));
                    }
                    if positions.len() > 1_000_000 {
                        return Err(format!("{tag}.geo.verts: over the 1M-vertex v1 cap"));
                    }
                    let indices: Vec<u32> = match &m.geo.indices {
                        Some(ix) => {
                            for (j, k) in ix.iter().enumerate() {
                                if *k as usize >= positions.len() {
                                    return Err(format!("{tag}.geo.indices[{j}]: index {k} out of range ({})", positions.len()));
                                }
                            }
                            if ix.len() % 3 != 0 {
                                return Err(format!("{tag}.geo.indices: length must be a multiple of 3, got {}", ix.len()));
                            }
                            ix.clone()
                        }
                        None => {
                            if positions.len() % 3 != 0 {
                                return Err(format!("{tag}.geo: without indices, verts must form whole triangles (multiple of 3 vertices)"));
                            }
                            (0..positions.len() as u32).collect()
                        }
                    };
                    let normals: Vec<[f32; 3]> = match &m.geo.normals {
                        Some(n) => {
                            if n.len() != positions.len() * 3 {
                                return Err(format!(
                                    "{tag}.geo.normals: need {} numbers (3 per vertex), got {}",
                                    positions.len() * 3,
                                    n.len()
                                ));
                            }
                            if n.iter().any(|x| !x.is_finite()) {
                                return Err(format!("{tag}.geo.normals: must be finite numbers"));
                            }
                            n.chunks_exact(3)
                                .map(|c| {
                                    let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
                                    if l > 1e-12 { [c[0] / l, c[1] / l, c[2] / l] } else { [0.0, 1.0, 0.0] }
                                })
                                .collect()
                        }
                        None => derive_smooth_normals(&positions, &indices),
                    };
                    let uvs: Vec<[f32; 2]> = match &m.geo.uvs {
                        Some(u) => {
                            if u.len() != positions.len() * 2 {
                                return Err(format!(
                                    "{tag}.geo.uvs: need {} numbers (2 per vertex), got {}",
                                    positions.len() * 2,
                                    u.len()
                                ));
                            }
                            u.chunks_exact(2).map(|c| [c[0], c[1]]).collect()
                        }
                        None => positions.iter().map(|p| [p[0] + 0.5, p[1] + 0.5]).collect(),
                    };
                    let verts = positions
                        .into_iter()
                        .zip(normals)
                        .zip(uvs)
                        .map(|((pos, normal), uv)| Vertex3 { pos, normal, uv })
                        .collect();
                    Geometry::Tris { verts, indices }
                }
                other => return Err(format!("{tag}.geo.kind must be one of box|plane|sphere|tris, got \"{other}\"")),
            };
            let mat = &m.material;
            let base_color = color(&format!("{tag}.material"), &mat.color)?;
            if !mat.metallic.is_finite() || !(0.0..=1.0).contains(&mat.metallic) {
                return Err(format!("{tag}.material.metal must be in [0, 1], got {}", mat.metallic));
            }
            if !mat.roughness.is_finite() || !(0.0..=1.0).contains(&mat.roughness) {
                return Err(format!("{tag}.material.rough must be in [0, 1], got {}", mat.roughness));
            }
            let cull = match mat.cull.as_str() {
                "none" => FaceCull::None,
                "back" => FaceCull::Back,
                "front" => FaceCull::Front,
                other => return Err(format!("{tag}.material.cull must be one of none|back|front, got \"{other}\"")),
            };
            let material = Material {
                base_color,
                metallic: mat.metallic,
                roughness: mat.roughness,
                emissive: emissive(&format!("{tag}.material"), &mat.emissive)?,
                texture_id: mat.texture_id,
                cull,
            };
            let pos = f3(&tag, &m.transform.pos, "transform.pos")?;
            let rot = f3(&tag, &m.transform.rot, "transform.rotEulerDeg")?;
            if m.transform.scale.iter().any(|x| !x.is_finite()) {
                return Err(format!("{tag}: transform.scale must be finite numbers"));
            }
            let scl = scale_vec(&m.transform.scale).map_err(|e| format!("{tag}: {e}"))?;
            let transform = match &m.transform.matrix {
                Some(v) => {
                    if v.len() != 16 || v.iter().any(|x| !x.is_finite()) {
                        return Err(format!("{tag}.transform.matrix must be 16 finite numbers, got {}", v.len()));
                    }
                    let mut a = [0.0f32; 16];
                    a.copy_from_slice(v);
                    Mat4::from_cols_array(&a)
                }
                None => mat4_from_trs(pos, rot, scl),
            };
            let bounds = geometry.bounds();
            let mut instances = Vec::new();
            for (j, it) in m.instances.iter().enumerate() {
                let tag = format!("{tag}.instances[{j}]");
                let pos = f3(&tag, &it.pos, "pos")?;
                let rot = f3(&tag, &it.rot, "rotEulerDeg")?;
                if it.scale.iter().any(|x| !x.is_finite()) {
                    return Err(format!("{tag}: scale must be finite numbers"));
                }
                let scl = scale_vec(&it.scale).map_err(|e| format!("{tag}: {e}"))?;
                instances.push(mat4_from_trs(pos, rot, scl));
            }
            meshes.push(Mesh { geometry, material, transform, instances, bounds });
        }

        let mut lights = Vec::with_capacity(desc.lights.len());
        for (i, l) in desc.lights.iter().enumerate() {
            let tag = format!("scene.lights[{i}]");
            match l.kind.as_str() {
                "dir" => {
                    let dir = f3(&tag, &l.dir, "dir")?;
                    let color = emissive(&tag, &l.color)?;
                    if !l.intensity.is_finite() || l.intensity < 0.0 {
                        return Err(format!("{tag}: intensity must be >= 0, got {}", l.intensity));
                    }
                    lights.push(Light::Directional { dir: Vec3::from(dir), color, intensity: l.intensity });
                }
                "ambient" => {
                    let color = emissive(&tag, &l.color)?;
                    if !l.intensity.is_finite() || l.intensity < 0.0 {
                        return Err(format!("{tag}: intensity must be >= 0, got {}", l.intensity));
                    }
                    lights.push(Light::Ambient { color, intensity: l.intensity });
                }
                "point" => {
                    let pos = f3(&tag, &l.pos, "pos")?;
                    let color = emissive(&tag, &l.color)?;
                    if !l.intensity.is_finite() || l.intensity < 0.0 {
                        return Err(format!("{tag}: intensity must be >= 0, got {}", l.intensity));
                    }
                    if !l.range.is_finite() || l.range < 0.0 {
                        return Err(format!("{tag}: range must be >= 0, got {}", l.range));
                    }
                    lights.push(Light::Point { pos: Vec3::from(pos), color, intensity: l.intensity, range: l.range });
                }
                other => return Err(format!("{tag}: kind must be one of dir|ambient|point, got \"{other}\"")),
            }
        }

        let shadows = match desc.shadows {
            ShadowsDesc::Flag(enabled) => ShadowSettings { enabled, ..ShadowSettings::default() },
            ShadowsDesc::Config { enabled, map_size, bias, point } => {
                if !(16..=8192).contains(&map_size) {
                    return Err(format!("scene.shadows.mapSize must be in 16..=8192, got {map_size}"));
                }
                if !bias.is_finite() || bias < 0.0 {
                    return Err(format!("scene.shadows.bias must be a finite value >= 0, got {bias}"));
                }
                ShadowSettings { enabled, map_size: map_size.next_power_of_two().min(8192), bias, point }
            }
        };

        Ok(Scene { camera, meshes, lights, shadows, revision: 0 })
    }
}

// -------------------------------------------------------------------------------------------
// Document-local scenes and materials
// -------------------------------------------------------------------------------------------

// GPU cache keys must stay unique when a renderer switches documents or a display
// list snapshot is edited. No resource or lookup table lives behind this counter.
fn revision() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone)]
pub(crate) struct Texture {
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub revision: u64,
}

/// Script textures are document-local, imported image indices are file-local.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum TextureKey {
    Script(u32),
    Embedded(SceneId, u32),
}

/// Document-local scene descriptions. Display-list snapshots share immutable payloads.
#[derive(Debug, Default, Clone)]
pub struct SceneStore {
    scenes: HashMap<SceneId, Arc<Scene>>,
    pub(crate) textures: HashMap<TextureKey, Texture>,
    pub(crate) texture_revision: u64,
}

impl SceneStore {
    pub fn new() -> Self {
        SceneStore::default()
    }

    /// Parse, validate and insert/replace the scene under `id`. Re-upserts bump the
    /// revision so the renderer rebuilds cached GPU buffers.
    pub fn upsert_json(&mut self, id: SceneId, desc_json: &str) -> Result<(), String> {
        let mut scene = Scene::from_json(desc_json)?;
        scene.revision = revision();
        // Fresh Arc on every upsert so renderers see a new allocation and rebuild
        // their cached GPU buffers when the scene is replaced.
        if self.scenes.insert(id, Arc::new(scene)).is_some() {
            self.remove_embedded(id);
        }
        Ok(())
    }

    pub fn remove(&mut self, id: SceneId) -> bool {
        if self.scenes.remove(&id).is_none() {
            return false;
        }
        self.remove_embedded(id);
        true
    }

    fn remove_embedded(&mut self, id: SceneId) {
        let before = self.textures.len();
        self.textures.retain(|key, _| !matches!(key, TextureKey::Embedded(owner, _) if *owner == id));
        if self.textures.len() != before {
            self.texture_revision = revision();
        }
    }

    /// Validate the whole import before committing either geometry or textures.
    pub fn upsert_gltf(&mut self, id: SceneId, loaded: crate::gltf::Loaded) -> Result<String, String> {
        for tex in &loaded.textures {
            Self::validate_texture(&tex.rgba, tex.width, tex.height)?;
        }
        self.upsert_json(id, &loaded.scene_json)?;
        for tex in loaded.textures {
            self.insert_texture(TextureKey::Embedded(id, tex.id), tex.rgba, tex.width, tex.height);
        }
        Ok(loaded.scene_json)
    }

    pub(crate) fn texture_key(&self, scene: SceneId, id: u32) -> TextureKey {
        let embedded = TextureKey::Embedded(scene, id);
        if id >= crate::gltf::TEXTURE_ID_BASE && self.textures.contains_key(&embedded) {
            embedded
        } else {
            TextureKey::Script(id)
        }
    }

    /// Borrow the scene by dereferencing the stored [`Arc`].
    pub fn get(&self, id: SceneId) -> Option<&Scene> {
        self.scenes.get(&id).map(|a| a.as_ref())
    }

    /// Cheap refcount-bump clone of the stored scene handle.
    pub fn get_arc(&self, id: SceneId) -> Option<Arc<Scene>> {
        self.scenes.get(&id).cloned()
    }

    pub fn ids(&self) -> Vec<SceneId> {
        self.scenes.keys().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.scenes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.scenes.is_empty()
    }
}

impl SceneStore {
    /// Stage an RGBA texture for a material `textureId`. The renderer uploads it on its
    /// next frame; oversized payloads are rejected to bound GPU memory.
    pub fn set_scene_texture(
        &mut self,
        id: u32,
        rgba: Vec<u8>,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        Self::validate_texture(&rgba, width, height)?;
        self.insert_texture(TextureKey::Script(id), rgba, width, height);
        Ok(())
    }

    fn validate_texture(rgba: &[u8], width: u32, height: u32) -> Result<(), String> {
        if width == 0 || height == 0 || width > 2048 || height > 2048 {
            return Err(format!(
                "texture size {width}x{height} out of range (1..2048)"
            ));
        }
        if rgba.len() != width as usize * height as usize * 4 {
            return Err(format!(
                "invalid texture payload length for {width}x{height}"
            ));
        }
        Ok(())
    }

    fn insert_texture(&mut self, id: TextureKey, rgba: Vec<u8>, width: u32, height: u32) {
        self.texture_revision = revision();
        self.textures.insert(
            id,
            Texture {
                rgba: Arc::new(rgba),
                width,
                height,
                revision: self.texture_revision,
            },
        );
    }

    pub fn has_scene_texture(&self, id: u32) -> bool {
        self.textures.contains_key(&TextureKey::Script(id))
    }

    pub fn remove_scene_texture(&mut self, id: u32) {
        if self.textures.remove(&TextureKey::Script(id)).is_some() {
            self.texture_revision = revision();
        }
    }

    /// Diagnostic: how many directional / point lights the GPU scene at `id` will shade.
    /// Used by cross-crate bridge tests and the inspector; returns (0, 0) for a missing scene.
    pub fn scene_light_counts(&self, id: SceneId) -> (u32, u32) {
        let Some(scene) = self.get(id) else {
            return (0, 0);
        };
        let lighting = scene.lighting();
        (lighting.dir_count, lighting.point_count)
    }
}

// -------------------------------------------------------------------------------------------
// Display-list viewport handed to the renderer
// -------------------------------------------------------------------------------------------

/// One scene's on-screen viewport in **physical pixels** (already scaled + clipped).
#[derive(Debug, Clone, Copy)]
pub struct SceneDraw {
    pub scene_id: SceneId,
    /// x, y, w, h in physical pixels, top-left origin.
    pub rect_px: [f32; 4],
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: &str = r#"{
        "camera": { "fovY": 60, "near": 0.1, "far": 100, "position": [0, 1, 5], "lookAt": [0, 0, 0] },
        "meshes": [ { "geo": { "kind": "box" },
                      "material": { "color": [1, 0, 0, 1], "metal": 0.1, "rough": 0.5, "emissive": [0, 0, 0] },
                      "transform": { "pos": [0, 0, 0], "rotEulerDeg": [0, 30, 0], "scale": [2, 1, 1] } } ],
        "lights": [ { "kind": "dir", "dir": [0.4, -1, 0.6], "color": [1, 1, 1], "intensity": 1.2 },
                    { "kind": "ambient", "color": [0.5, 0.5, 0.6], "intensity": 0.5 } ]
    }"#;

    #[test]
    fn parses_the_full_contract() {
        let s = Scene::from_json(BOX).unwrap();
        assert_eq!(s.camera.fov_y_deg, 60.0);
        assert_eq!(s.meshes.len(), 1);
        assert!(matches!(s.meshes[0].geometry, Geometry::Box));
        assert_eq!(s.meshes[0].material.base_color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(s.lights.len(), 2);
        let (dir, col) = s.key_light();
        assert!((dir.length() - 1.0).abs() < 1e-6, "key light dir is normalized");
        assert_eq!(col, [1.2, 1.2, 1.2]);
        assert_eq!(s.ambient(), [0.25, 0.25, 0.3]);
    }

    #[test]
    fn material_cull_selects_a_face_mode() {
        for (cull, expected) in [
            ("none", FaceCull::None),
            ("back", FaceCull::Back),
            ("front", FaceCull::Front),
        ] {
            let json = format!(r#"{{"meshes":[{{"material":{{"cull":"{cull}"}}}}]}}"#);
            let s = Scene::from_json(&json).unwrap();
            assert_eq!(s.meshes[0].material.cull, expected);
        }
        assert!(Scene::from_json(r#"{"meshes":[{"material":{"cull":"both"}}]}"#)
            .unwrap_err()
            .contains("cull"));
    }

    #[test]
    fn multiple_directional_and_point_lights_pack_into_the_frame_block() {
        let json = r#"{
            "meshes": [{ "geo": { "kind": "box" } }],
            "lights": [
                { "kind": "dir", "dir": [1,0,0], "color": [1,0,0], "intensity": 1.0 },
                { "kind": "dir", "dir": [0,1,0], "color": [0,1,0], "intensity": 0.5 },
                { "kind": "point", "pos": [0,2,0], "color": [0,0,1], "intensity": 2.0, "range": 5.0 },
                { "kind": "ambient", "color": [0.2,0.2,0.2], "intensity": 1.0 }
            ]
        }"#;
        let s = Scene::from_json(json).unwrap();
        let l = s.lighting();
        assert_eq!(l.dir_count, 2);
        assert_eq!(l.point_count, 1);
        assert!((l.dir[0][0] - 1.0).abs() < 1e-6, "first dir normalized +X");
        assert_eq!(l.dir[0][3], 1.0);
        assert_eq!(l.dir[1][3], 0.5);
        assert_eq!(l.point[0], [0.0, 2.0, 0.0, 5.0]);
        assert_eq!(l.point_color[0], [0.0, 0.0, 1.0, 2.0]);
        assert_eq!(l.ambient, [0.2, 0.2, 0.2]);
        // Capacity is bounded: a 9th light is parsed but not shaded.
        let many = format!(r#"{{"lights":[{}]}}"#, (0..9).map(|_| r#"{"kind":"dir","dir":[1,0,0]}"#).collect::<Vec<_>>().join(","));
        assert_eq!(Scene::from_json(&many).unwrap().lighting().dir_count, MAX_DIR_LIGHTS as u32);
    }

    #[test]
    fn defaults_and_invalid_values() {
        let s = Scene::from_json("{}").unwrap();
        assert!(s.meshes.is_empty());
        assert!(s.lights.is_empty(), "empty lights: renderer falls back to defaults");
        assert_eq!(s.key_light().1, [1.0, 1.0, 1.0]);
        assert_eq!(s.ambient(), [0.35, 0.35, 0.35]);
        for (json, field) in [
            (r#"{"camera":{"fovY":0}}"#, "fovY"),
            (r#"{"camera":{"fovY":180}}"#, "fovY"),
            (r#"{"camera":{"near":-1}}"#, "near"),
            (r#"{"camera":{"near":5,"far":5}}"#, "far"),
            (r#"{"meshes":[{"geo":{"kind":"teapot"}}]}"#, "geo.kind"),
            (r#"{"meshes":[{"geo":{"kind":"tris"}}]}"#, "verts"),
            (r#"{"meshes":[{"geo":{"kind":"tris","verts":[0,1]}}]}"#, "verts"),
            (r#"{"meshes":[{"material":{"color":[1,2]}}]}"#, "color"),
            (r#"{"meshes":[{"material":{"metal":2}}]}"#, "metal"),
            (r#"{"meshes":[{"transform":{"scale":[1,2]}}]}"#, "scale"),
            (r#"{"lights":[{"kind":"spot"}]}"#, "kind"),
            (r#"{"lights":[{"kind":"point","pos":[1,2]}]}"#, "pos"),
            (r#"{"meshes":[{"geo":{"kind":"tris","verts":[[0,0,0],[1,0,0]]}}]}"#, "verts"),
        ] {
            let err = Scene::from_json(json).unwrap_err();
            assert!(err.contains(field), "{json} -> {err} (want {field})");
        }
        assert!(Scene::from_json("{oops").is_err(), "malformed JSON errors");
    }

    #[test]
    fn tris_parses_and_derives_normals() {
        let s = Scene::from_json(
            r#"{"meshes":[{"geo":{"kind":"tris",
                "verts":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],
                "indices":[0,1,2, 0,2,3]}}]}"#,
        )
        .unwrap();
        let Geometry::Tris { verts, indices } = &s.meshes[0].geometry else { panic!("want tris") };
        assert_eq!((verts.len(), indices.len()), (4, 6));
        for v in verts {
            let l = (v.normal[0].powi(2) + v.normal[1].powi(2) + v.normal[2].powi(2)).sqrt();
            assert!((l - 1.0).abs() < 1e-5, "normals are unit: {v:?}");
        }
        // Flat verts + explicit normals round-trip too.
        let s = Scene::from_json(
            r#"{"meshes":[{"geo":{"kind":"tris",
                "verts":[0,0,0, 1,0,0, 0,1,0],
                "normals":[0,0,1, 0,0,1, 0,0,1]}}]}"#,
        )
        .unwrap();
        let Geometry::Tris { verts, indices } = &s.meshes[0].geometry else { panic!("want tris") };
        assert_eq!((verts.len(), indices.len()), (3, 3));
        assert_eq!(verts[0].normal, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn transform_matrix_order_is_t_rz_ry_rx_s() {
        // 90° yaw turns +X into -Z; scale applies first, translation last.
        let m = mat4_from_trs([10.0, 0.0, 0.0], [0.0, 90.0, 0.0], [2.0, 1.0, 1.0]);
        let p = m.transform_point3(Vec3::new(1.0, 0.0, 0.0));
        assert!((p - Vec3::new(10.0, 0.0, -2.0)).length() < 1e-4, "got {p:?}");
        // Identity is exact.
        assert_eq!(mat4_from_trs([0.0; 3], [0.0; 3], [1.0; 3]), Mat4::IDENTITY);
    }

    #[test]
    fn camera_projects_near_to_zero_and_far_to_one() {
        let c = Camera::default();
        let vp = c.view_proj(1.0, 1.0);
        let fwd = (c.target - c.position).normalize();
        for (dist, want) in [(c.near, 0.0), (c.far, 1.0)] {
            let p = c.position + fwd * dist;
            let clip = vp * glam::Vec4::new(p.x, p.y, p.z, 1.0);
            let z = clip.z / clip.w;
            assert!((z - want).abs() < 0.02, "depth {dist} -> NDC z {z} (want {want})");
        }
        // Perspective depth is nonlinear: the midpoint lands near the far plane.
        let mid = c.position + fwd * ((c.near + c.far) / 2.0);
        let clip = vp * glam::Vec4::new(mid.x, mid.y, mid.z, 1.0);
        let z = clip.z / clip.w;
        assert!((0.9..1.0).contains(&z), "mid depth -> NDC z {z}");
    }

    #[test]
    fn frustum_culling_keeps_inside_and_drops_outside() {
        let mut store = SceneStore::new();
        store
            .upsert_json(
                7,
                r#"{"meshes":[
                    {"geo":{"kind":"box"},"transform":{"pos":[0,0,0]}},
                    {"geo":{"kind":"box"},"transform":{"pos":[0,0,50]}},
                    {"geo":{"kind":"box"},"transform":{"pos":[40,0,0]}}]}"#,
            )
            .unwrap();
        let s = store.get(7).unwrap();
        let vp = s.camera.view_proj(800.0, 600.0);
        let vis = s.visible_meshes(&vp);
        assert_eq!(vis, vec![0], "origin box visible; far-behind and far-right culled: {vis:?}");
        // A huge sphere around the camera is always visible.
        assert!(sphere_visible(&frustum_planes(&vp), s.camera.position, 1000.0));
        assert!(!sphere_visible(&frustum_planes(&vp), Vec3::new(0.0, 0.0, 50.0), 0.5));
    }

    #[test]
    fn procedural_geometry_is_indexed_and_outward() {
        for (name, (verts, idx), outward) in [
            ("box", build_box(), None),
            ("plane", build_plane(), Some(Vec3::Z)),
            ("sphere", build_sphere(), None),
        ] {
            assert!(!verts.is_empty() && idx.len() % 3 == 0, "{name}: indexed triangles");
            let mut checked = 0;
            for tri in idx.chunks_exact(3) {
                let (a, b, c) = (verts[tri[0] as usize].pos, verts[tri[1] as usize].pos, verts[tri[2] as usize].pos);
                let (u, v) = (Vec3::from([b[0] - a[0], b[1] - a[1], b[2] - a[2]]), Vec3::from([c[0] - a[0], c[1] - a[1], c[2] - a[2]]));
                let n = u.cross(v);
                if n.length() < 1e-12 {
                    continue; // degenerate pole triangle: zero area, harmless
                }
                // Closed shapes: outward = away from the centroid; the plane carries
                // its own +Y reference (its centroid is perpendicular to the normal).
                let expect = outward.unwrap_or_else(|| {
                    Vec3::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0).normalize()
                });
                assert!(n.normalize().dot(expect) > 0.0, "{name}: triangle {tri:?} winds inward");
                checked += 1;
            }
            assert!(checked > 0, "{name}: no testable triangles");
            assert!(verts.iter().all(|v| {
                let l = (v.normal[0].powi(2) + v.normal[1].powi(2) + v.normal[2].powi(2)).sqrt();
                (l - 1.0).abs() < 1e-6
            }));
        }
        let (verts, _) = build_box();
        assert_eq!(verts.len(), 24);
        let (sv, si) = build_sphere();
        assert_eq!((sv.len(), si.len()), (2 + 7 * 12, 12 * 3 + 6 * 12 * 6 + 12 * 3), "12x8 UV sphere with fanned poles");
    }

    #[test]
    fn store_contract_round_trips() {
        let mut store = SceneStore::new();
        assert!(store.is_empty());
        store.upsert_json(1, BOX).unwrap();
        store.upsert_json(2, "{}").unwrap();
        assert_eq!(store.len(), 2);
        let r1 = store.get(1).unwrap().revision;
        store.upsert_json(1, "{}").unwrap();
        assert!(store.get(1).unwrap().revision > r1, "re-upsert bumps the revision");
        assert!(store.get(1).unwrap().meshes.is_empty(), "replace, not merge");
        assert!(store.remove(2));
        assert!(!store.remove(2));
        assert!(store.upsert_json(3, r#"{"camera":{"fovY":0}}"#).is_err(), "failed upsert leaves nothing");
        assert!(store.get(3).is_none());
    }

    #[test]
    fn embedded_image_indices_are_local_to_each_import() {
        use crate::gltf::{Loaded, StagedTexture, TEXTURE_ID_BASE};
        let id = TEXTURE_ID_BASE;
        let mut store = SceneStore::new();
        store.set_scene_texture(id, vec![0; 4], 1, 1).unwrap();
        for owner in [1, 2] {
            let tex = StagedTexture { id, rgba: vec![owner as u8; 4], width: 1, height: 1 };
            let file = Loaded { scene_json: BOX.into(), textures: vec![tex], meshes: 1, triangles: 12 };
            store.upsert_gltf(owner, file).unwrap();
        }
        assert_eq!(store.textures[&store.texture_key(1, id)].rgba[0], 1);
        store.remove(1);
        assert_eq!(store.textures[&store.texture_key(2, id)].rgba[0], 2);
        store.upsert_json(2, BOX).unwrap();
        assert_eq!(store.textures.len(), 1);
        assert_eq!(store.textures[&store.texture_key(2, id)].rgba[0], 0);
    }

    #[test]
    fn scene_handles_are_cheap_arc_clones() {
        // Local store: two get_arc handles share the same allocation.
        let mut store = SceneStore::new();
        store.upsert_json(1, BOX).unwrap();
        let a = store.get_arc(1).unwrap();
        let b = store.get_arc(1).unwrap();
        assert!(Arc::ptr_eq(&a, &b), "get_arc must clone the Arc, not the Scene");
        assert_eq!(a.revision, b.revision);

        // A second store with the same id can be removed independently.
        const ID: SceneId = 1;
        let mut other = SceneStore::new();
        other.upsert_json(ID, BOX).unwrap();
        let c = other.get_arc(ID).unwrap();
        let d = other.get_arc(ID).unwrap();
        assert!(Arc::ptr_eq(&c, &d), "get_arc must return the same Arc twice");
        assert!(other.remove(ID));
        assert!(store.get(ID).is_some());
        assert!(other.get_arc(ID).is_none(), "lookup after remove returns None");
    }

    #[test]
    fn world_sphere_grows_with_scale() {
        let m = Mesh {
            geometry: Geometry::Box,
            material: Material::default(),
            transform: mat4_from_trs([5.0, 0.0, 0.0], [0.0; 3], [2.0, 1.0, 1.0]),
            instances: Vec::new(),
            bounds: Geometry::Box.bounds(),
        };
        let (c, r) = m.world_sphere();
        assert_eq!(c, [5.0, 0.0, 0.0]);
        assert!((r - 0.8660255 * 2.0).abs() < 1e-5, "{r}");
    }
}
