//! Forward 3D pass: metallic/roughness PBR (GGX) with up to 4 directional + 4 point lights,
//! a summed ambient (environment) term, and shadow maps.
//!
//! Two uniform buffers carry per-scene frame blocks (view-projection, camera, lights, shadow
//! view) and per-mesh blocks (material). Geometry is drawn with one instance buffer per frame:
//! every draw supplies model and normal matrices per instance, so N copies of a mesh are one
//! draw call and a single mesh is an instance count of one.
//!
//! Shadows: the first directional light uses a 2D depth map (3×3 PCF, one cascade fitted to the
//! whole scene) and the first point light uses a cube map (single tap). Both are comparison
//! samplers; the normal is offset by one shadow texel to suppress surface acne.
//!
//! Approximations, stated so scenes can be designed around them: no image-based lighting (the
//! environment is the summed `ambient` light, and the split-sum specular term is the analytic
//! UE4 fit rather than a prefiltered probe plus BRDF LUT), no area lights, single-scatter GGX
//! with a Smith-Schlick visibility term, no tonemapping and no sRGB decode/encode (material
//! colours, textures and light colours are treated as linear).

const MAX_DIR: u32 = 4u;
const MAX_POINT: u32 = 4u;
const PI: f32 = 3.14159265;

struct Frame {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,
    // xyz = travel direction, w = intensity.
    dir: array<vec4<f32>, 4>,
    dir_color: array<vec4<f32>, 4>,
    // xyz = position, w = range (<= 0 = infinite).
    point: array<vec4<f32>, 4>,
    point_color: array<vec4<f32>, 4>,
    // x = directional count, y = point count.
    counts: vec4<f32>,
    ambient: vec4<f32>,
    light_vp: mat4x4<f32>,
    // x = shadows on, y = directional map size, z = 1/size, w = depth bias.
    shadow: vec4<f32>,
    // xyz = first point light's position, w = cube far plane (0 = no point shadow).
    point_shadow: vec4<f32>,
};

struct MeshU {
    base: vec4<f32>,
    emissive: vec4<f32>,
    // metal, roughness, unused, has_texture.
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<uniform> mesh: MeshU;
@group(0) @binding(2) var shadow_map: texture_depth_2d;
@group(0) @binding(3) var shadow_samp: sampler_comparison;
@group(0) @binding(4) var point_shadow_map: texture_depth_cube;
@group(0) @binding(5) var point_shadow_samp: sampler_comparison;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VSOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

// Per-instance model matrix (4 rows) and its inverse-transpose (3 rows).
@vertex
fn vs_main(
    @location(0) pos: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    @location(7) n0: vec4<f32>,
    @location(8) n1: vec4<f32>,
    @location(9) n2: vec4<f32>,
) -> VSOut {
    let model = mat4x4<f32>(m0, m1, m2, m3);
    let normal_mat = mat3x3<f32>(n0.xyz, n1.xyz, n2.xyz);
    let world = model * vec4<f32>(pos, 1.0);
    var out: VSOut;
    out.world = world.xyz;
    out.normal = normalize(normal_mat * nrm);
    out.uv = uv;
    out.clip = frame.view_proj * world;
    return out;
}

// Depth-only pass for the shadow maps: the same instance geometry, no fragment stage.
@vertex
fn vs_shadow(
    @location(0) pos: vec3<f32>,
    @location(1) nrm: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    @location(7) n0: vec4<f32>,
    @location(8) n1: vec4<f32>,
    @location(9) n2: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    _ = nrm;
    _ = uv;
    _ = n0;
    _ = n1;
    _ = n2;
    let model = mat4x4<f32>(m0, m1, m2, m3);
    return frame.view_proj * model * vec4<f32>(pos, 1.0);
}

fn distribution_ggx(n_dot_h: f32, rough: f32) -> f32 {
    let a = rough * rough;
    let a2 = a * a;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / max(PI * d * d, 1e-6);
}

fn visibility_smith(n_dot_v: f32, n_dot_l: f32, rough: f32) -> f32 {
    // Smith with the Schlick-GGX approximation, already divided by 4·NdotL·NdotV (the
    // visibility form), so the specular term is D · V · F.
    let k = (rough + 1.0) * (rough + 1.0) / 8.0;
    let gv = n_dot_v / (n_dot_v * (1.0 - k) + k);
    let gl = n_dot_l / (n_dot_l * (1.0 - k) + k);
    return gv * gl / max(4.0 * n_dot_v * n_dot_l, 1e-5);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

// Analytic split-sum environment BRDF (Karis, "Physically Based Shading on Mobile,"
// used by UE4): a fit for the prefiltered-probe × BRDF-LUT product without either texture.
fn env_brdf_approx(f0: vec3<f32>, rough: f32, n_dot_v: f32) -> vec3<f32> {
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let r = rough * c0 + c1;
    let a004 = min(r.x * r.x, exp2(-9.28 * n_dot_v)) * r.x + r.y;
    let ab = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    return f0 * ab.x + vec3<f32>(ab.y);
}

fn directional_shadow(world: vec3<f32>, n: vec3<f32>) -> f32 {
    if (frame.shadow.x < 0.5) {
        return 1.0;
    }
    let texel = frame.shadow.z;
    let bias = frame.shadow.w;
    let lp = frame.light_vp * vec4<f32>(world + n * texel * 2.0, 1.0);
    let uv = lp.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || lp.z > 1.0) {
        return 1.0;
    }
    let compare = lp.z - bias;
    var lit = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            lit = lit + textureSampleCompareLevel(shadow_map, shadow_samp, uv + offset, compare);
        }
    }
    return lit / 9.0;
}

fn point_shadow(world: vec3<f32>, n: vec3<f32>) -> f32 {
    let far = frame.point_shadow.w;
    if (far <= 0.0) {
        return 1.0;
    }
    let delta = world - frame.point_shadow.xyz;
    let dist = length(delta);
    let bias = frame.shadow.w * 6.0;
    let dir = delta / max(dist, 1e-5) + n * (bias * 2.0);
    // Cube depths are stored through the same perspective projection the faces were rendered
    // with, so the fragment's distance has to be projected the same way before comparing.
    let near = far * 0.01;
    let compare = far * (dist - near) / (dist * (far - near)) - bias;
    return textureSampleCompareLevel(point_shadow_map, point_shadow_samp, dir, compare);
}

@fragment
fn fs_main(in: VSOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let v = normalize(frame.cam_pos.xyz - in.world);
    let n_dot_v = max(dot(n, v), 1e-4);
    let metal = clamp(mesh.params.x, 0.0, 1.0);
    let rough = clamp(mesh.params.y, 0.04, 1.0);
    var albedo = mesh.base.rgb;
    var alpha = mesh.base.a;
    if (mesh.params.w > 0.5) {
        let t = textureSample(tex, samp, in.uv);
        albedo = albedo * t.rgb;
        alpha = alpha * t.a;
    }
    let f0 = mix(vec3<f32>(0.04), albedo, metal);
    let diffuse_color = albedo * (1.0 - metal);
    var lo = vec3<f32>(0.0);

    for (var i = 0u; i < MAX_DIR; i = i + 1u) {
        if (f32(i) >= frame.counts.x) { break; }
        let dl = frame.dir[i];
        let l = normalize(-dl.xyz);
        let n_dot_l = max(dot(n, l), 0.0);
        if (n_dot_l <= 0.0) { continue; }
        let h = normalize(l + v);
        let n_dot_h = max(dot(n, h), 0.0);
        let h_dot_v = max(dot(h, v), 0.0);
        let f = fresnel_schlick(h_dot_v, f0);
        let spec = distribution_ggx(n_dot_h, rough) * visibility_smith(n_dot_v, n_dot_l, rough) * f;
        let diffuse = (vec3<f32>(1.0) - f) * diffuse_color / PI;
        var shadow = 1.0;
        // Only the first directional light casts; the map holds that light's view.
        if (i == 0u) {
            shadow = directional_shadow(in.world, n);
        }
        let radiance = frame.dir_color[i].rgb * dl.w * PI;
        lo = lo + (diffuse + spec) * radiance * n_dot_l * shadow;
    }

    for (var i = 0u; i < MAX_POINT; i = i + 1u) {
        if (f32(i) >= frame.counts.y) { break; }
        let pl = frame.point[i];
        let delta = pl.xyz - in.world;
        let dist = length(delta);
        let l = delta / max(dist, 1e-4);
        let n_dot_l = max(dot(n, l), 0.0);
        if (n_dot_l <= 0.0) { continue; }
        var atten = 1.0;
        if (pl.w > 0.0) {
            atten = pow(clamp(1.0 - dist / pl.w, 0.0, 1.0), 2.0);
        }
        let h = normalize(l + v);
        let n_dot_h = max(dot(n, h), 0.0);
        let h_dot_v = max(dot(h, v), 0.0);
        let f = fresnel_schlick(h_dot_v, f0);
        let spec = distribution_ggx(n_dot_h, rough) * visibility_smith(n_dot_v, n_dot_l, rough) * f;
        let diffuse = (vec3<f32>(1.0) - f) * diffuse_color / PI;
        var shadow = 1.0;
        if (i == 0u) {
            shadow = point_shadow(in.world, n);
        }
        let pc = frame.point_color[i];
        let radiance = pc.rgb * pc.a * atten * PI;
        lo = lo + (diffuse + spec) * radiance * n_dot_l * shadow;
    }

    // Environment: the summed ambient light stands in for an IBL probe.
    let env = frame.ambient.rgb;
    let ambient_diffuse = diffuse_color * env;
    let ambient_specular = env * env_brdf_approx(f0, rough, n_dot_v);
    let col = lo + ambient_diffuse + ambient_specular + mesh.emissive.rgb;
    return vec4<f32>(col, alpha);
}
