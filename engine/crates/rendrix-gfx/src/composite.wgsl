// Offscreen layer compositor. A layer's children are rasterised into a transparent RGBA8
// texture; this pass composites that texture over the frame, optionally sampling the
// backdrop that was painted before it. All sampling uses explicit LOD so the shader is
// safe next to the polygon `discard` (which makes control flow non-uniform).
//
// Blur is separable: `fs_blur_h` runs a horizontal 1-D Gaussian into a layer-sized
// intermediate target, then `fs_main` samples that intermediate with the matching
// vertical 1-D Gaussian. This is 7+7 taps instead of a 7x7 (49-tap) product. Taps sit
// at half-integer multiples of `texel * sigma` (symmetric +/-3.5 sigma): a tap grid
// aligned on whole sigmas over-weights a sample exactly one sigma from a hard edge,
// while the half-texel offsets give the correct Gaussian profile.
//
// Backdrop-filter layers are drawn with a REPLACE blend target: the framebuffer already
// contains the *unfiltered* backdrop, so adding a filtered copy of it a second time
// (the old `out + backdrop*(1-out.a)` followed by premultiplied blending) double-applied
// translucent page backgrounds. Instead the shader builds the complete final pixel and
// writes it verbatim, cross-fading with the raw backdrop only at antialiased edges.
// Opaque backdrops produce bit-identical output because the filtered copy has alpha 1
// and fully replaces the destination there.

struct LayerU {
    viewport: vec4<f32>,       // xy = target size in device px; z = blur sigma (blur pass); w = mode/source
    layer_texel: vec4<f32>,    // xy = 1 / layer texture size (also the blur source texel)
    backdrop_texel: vec4<f32>, // xy = 1 / backdrop texture size
    rect: vec4<f32>,           // layer bounds in device px
    params: vec4<f32>,         // opacity, content sigma, backdrop sigma, corner radius
    fx: vec4<f32>,         // grayscale, brightness, has-backdrop, polygon point count
    fx2: vec4<f32>,            // xy = backdrop grayscale / brightness from backdrop-filter; z = mix-blend-mode code
    mask: vec4<f32>,           // mask box in layer-local device px (xy = origin, zw = size); zw <= 0 = no mask
    mask_uv: vec4<f32>,        // xy = mask texture origin, zw = extent (atlas slots land inside)
    // Colour matrices for `filter` (cm) and `backdrop-filter` (bcm): rows 0..2 are
    // [m0, m1, m2, offset] for r/g/b on unpremultiplied colour, row 3.x multiplies alpha.
    cm: array<vec4<f32>, 4>,
    bcm: array<vec4<f32>, 4>,
    // Projected layers (3D transforms with perspective): the quad's four corners as
    // homogeneous device coordinates (x·w, y·w, w), in vertex order 0..3. `qw.x > 0`
    // switches the vertex shader to them; uv still spans the layer texture.
    qx: vec4<f32>,
    qy: vec4<f32>,
    qw: vec4<f32>,
    quv: vec4<f32>,            // uv inset of the content inside the padded texture (x0, y0, x1, y1)
};

// `viewport.w` selects the compositing mode in fs_main:
//   0.0 = premultiplied-alpha blend (normal layers, unchanged byte-for-byte)
//   1.0 = REPLACE blend, backdrop already resolved into `out`
//   2.0 = REPLACE blend, plain copy (blit / no edge cross-fade)
const MODE_PREMUL: f32 = 0.0;
const MODE_REPLACE_BACKDROP: f32 = 1.0;
const MODE_REPLACE_PLAIN: f32 = 2.0;

@group(0) @binding(0) var<uniform> u: LayerU;
// Uniform rather than storage: WebGL2 has no SSBOs. vec4 gives the 16-byte
// uniform-array stride WGSL requires; only .xy is used.
@group(0) @binding(1) var<uniform> poly: array<vec4<f32>, 64>;
@group(1) @binding(0) var layer_tex: texture_2d<f32>;
@group(1) @binding(1) var backdrop_tex: texture_2d<f32>;
@group(1) @binding(2) var raw_backdrop_tex: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;
@group(1) @binding(4) var mask_tex: texture_2d<f32>;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VOut {
    let corner = vec2<f32>(f32(vi & 1u), f32((vi >> 1u) & 1u));
    var o: VOut;
    if (u.qw.x > 0.0) {
        // Perspective-correct: hand the rasterizer the homogeneous w, so uv interpolates
        // in the plane of the box rather than across the screen.
        let x = u.qx[vi];
        let y = u.qy[vi];
        let w = u.qw[vi];
        o.pos = vec4<f32>(x / u.viewport.x * 2.0 - w, w - y / u.viewport.y * 2.0, 0.0, w);
        o.uv = mix(u.quv.xy, u.quv.zw, corner);
        return o;
    }
    let p = u.rect.xy + corner * u.rect.zw;
    o.pos = vec4<f32>(p.x / u.viewport.x * 2.0 - 1.0, 1.0 - p.y / u.viewport.y * 2.0, 0.0, 1.0);
    o.uv = corner;
    return o;
}

// Full-screen blit vertex: three vertices cover the viewport with exact 1:1 UVs.
@vertex
fn vs_blit(@builtin(vertex_index) vi: u32) -> VOut {
    let p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0))[vi];
    var o: VOut;
    o.pos = vec4<f32>(p, 0.0, 1.0);
    o.uv = vec2<f32>((p.x + 1.0) * 0.5, 1.0 - (p.y + 1.0) * 0.5);
    return o;
}

@fragment
fn fs_blit(v: VOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(layer_tex, samp, v.uv, 0.0);
}

// Horizontal half of the separable Gaussian. `viewport.z` = sigma in source texels,
// `viewport.w` = 0 to sample layer_tex, 1 to sample backdrop_tex. `layer_texel.xy`
// carries the source texture's texel size. Explicit LOD keeps the discard-safe contract.
@fragment
fn fs_blur_h(v: VOut) -> @location(0) vec4<f32> {
    let sigma = u.viewport.z;
    if (sigma <= 0.05) {
        if (u.viewport.w > 0.5) {
            return textureSampleLevel(backdrop_tex, samp, v.uv, 0.0);
        }
        return textureSampleLevel(layer_tex, samp, v.uv, 0.0);
    }
    let step = max(u.layer_texel.xy * sigma, u.layer_texel.xy);
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    // Taps at -3.5 .. +3.5 sigma in one-sigma steps (half-integer offsets).
    for (var x = -4; x <= 3; x = x + 1) {
        let o = f32(x) + 0.5;
        let w = exp(-o * o * 0.5);
        let uv = v.uv + vec2<f32>(o * step.x, 0.0);
        var c: vec4<f32>;
        if (u.viewport.w > 0.5) {
            c = textureSampleLevel(backdrop_tex, samp, uv, 0.0);
        } else {
            c = textureSampleLevel(layer_tex, samp, uv, 0.0);
        }
        sum = sum + c * w;
        wsum = wsum + w;
    }
    return sum / wsum;
}

// Vertical half of the separable Gaussian, applied to the horizontal intermediate.
// With sigma ~ 0 this is a plain LOD-0 sample (the no-blur fast path).
fn blur_v(tex: texture_2d<f32>, uv: vec2<f32>, texel: vec2<f32>, sigma: f32) -> vec4<f32> {
    if (sigma <= 0.05) {
        return textureSampleLevel(tex, samp, uv, 0.0);
    }
    let step = max(texel.y * sigma, texel.y);
    var sum = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var y = -4; y <= 3; y = y + 1) {
        let o = f32(y) + 0.5;
        let w = exp(-o * o * 0.5);
        sum = sum + textureSampleLevel(tex, samp, uv + vec2<f32>(0.0, o * step), 0.0) * w;
        wsum = wsum + w;
    }
    return sum / wsum;
}

fn point_in_poly(p: vec2<f32>, n: u32) -> bool {
    if (n < 3u) { return true; }
    var inside = false;
    var j = n - 1u;
    for (var i = 0u; i < n; i = i + 1u) {
        let a = poly[i].xy;
        let b = poly[j].xy;
        if (((a.y > p.y) != (b.y > p.y)) && (p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x)) {
            inside = !inside;
        }
        j = i;
    }
    return inside;
}

// Pointwise filter functions (brightness, contrast, saturate, grayscale, sepia, invert,
// hue-rotate, opacity) folded into one colour matrix on the CPU. Offsets (contrast, invert)
// only make sense on straight colour, so unpremultiply, transform, clamp and premultiply.
fn color_matrix(c: vec4<f32>, m: array<vec4<f32>, 4>) -> vec4<f32> {
    if (c.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    let s = vec4<f32>(c.rgb / c.a, 1.0);
    let rgb = clamp(vec3<f32>(dot(m[0], s), dot(m[1], s), dot(m[2], s)), vec3<f32>(0.0), vec3<f32>(1.0));
    let a = clamp(c.a * m[3].x, 0.0, 1.0);
    return vec4<f32>(rgb * a, a);
}

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    let n = u32(u.fx.w + 0.5);
    // Polygon is stored in device px relative to the layer rect.
    if (!point_in_poly(v.uv * u.rect.zw, n)) { discard; }

    let mode = u.viewport.w;
    // Layer content: horizontally blurred intermediate (or the raw layer when sigma~0)
    // sampled vertically. The pass already carries the content's pointwise filters.
    var out = color_matrix(blur_v(layer_tex, v.uv, u.layer_texel.xy, u.params.y), u.cm);

    // `mix-blend-mode`: blend with the raw backdrop snapshot and write the result (REPLACE).
    if (u.fx2.z > 0.5) {
        let dst = textureSampleLevel(raw_backdrop_tex, samp, v.pos.xy / u.viewport.xy, 0.0);
        let src = out * u.params.x * coverage(v) * mask_alpha(v);
        return blend_pixels(src, dst, u32(u.fx2.z + 0.5));
    }

    if (u.fx.z > 0.5) {
        let screen_uv = v.pos.xy / u.viewport.xy;
        let backdrop = color_matrix(blur_v(backdrop_tex, screen_uv, u.backdrop_texel.xy, u.params.z), u.bcm);
        // Composite the filtered backdrop under the layer content once. The framebuffer
        // already holds the *unfiltered* backdrop, so this pass uses REPLACE blending and
        // writes the resolved pixel verbatim. `raw_backdrop_tex` is only used for the
        // antialiased rounded-corner cross-fade, never as a second backdrop layer.
        out = out + backdrop * (1.0 - out.a);
        if (mode > 0.5) {
            let raw = textureSampleLevel(raw_backdrop_tex, samp, screen_uv, 0.0);
            let resolved = out * u.params.x * mask_alpha(v);
            let cov = coverage(v);
            if (mode > 1.5) {
                return resolved;
            }
            return mix(raw, resolved, cov);
        }
    }

    // Rounded corners: symmetric SDF in device space.
    let cov = coverage(v);
    return out * u.params.x * cov * mask_alpha(v);
}

// Alpha mask (`mask-image`): the mask box is in layer-local device px, so the sample UV is
// the fragment's offset from that box. Outside the box alpha is 0; inside it the mask's
// alpha multiplies the premultiplied layer colour (the caller uploads a white 1x1 when no
// mask is set, and `u.mask.zw <= 0` skips the sample entirely).
fn mask_alpha(v: VOut) -> f32 {
    if (u.mask.z <= 0.0 || u.mask.w <= 0.0) {
        return 1.0;
    }
    let local = (v.pos.xy - u.rect.xy - u.mask.xy) / u.mask.zw;
    if (local.x < 0.0 || local.y < 0.0 || local.x > 1.0 || local.y > 1.0) {
        return 0.0;
    }
    return textureSampleLevel(mask_tex, samp, u.mask_uv.xy + local * u.mask_uv.zw, 0.0).a;
}

fn coverage(v: VOut) -> f32 {
    let half = u.rect.zw * 0.5;
    let center = u.rect.xy + half;
    let r = min(u.params.w, min(half.x, half.y));
    let q = abs(v.pos.xy - center) - half + vec2<f32>(r);
    let d = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
    return clamp(0.5 - d, 0.0, 1.0);
}

// ---------------------------------------------------------------------------------------
// mix-blend-mode (Compositing and Blending Level 1). Codes follow `BlendMode`:
// 1 multiply, 2 screen, 3 overlay, 4 darken, 5 lighten, 6 color-dodge, 7 color-burn,
// 8 hard-light, 9 soft-light, 10 difference, 11 exclusion, 12 hue, 13 saturation,
// 14 color, 15 luminosity, 16 plus-lighter. Inputs and output are premultiplied.
// ---------------------------------------------------------------------------------------

fn hard_light(cb: vec3<f32>, cs: vec3<f32>) -> vec3<f32> {
    let lo = cb * 2.0 * cs;
    let hi = cb + (2.0 * cs - 1.0) - cb * (2.0 * cs - 1.0);
    return select(hi, lo, cs <= vec3<f32>(0.5));
}

fn dodge1(b: f32, s: f32) -> f32 {
    if (b <= 0.0) { return 0.0; }
    if (s >= 1.0) { return 1.0; }
    return min(1.0, b / (1.0 - s));
}

fn burn1(b: f32, s: f32) -> f32 {
    if (b >= 1.0) { return 1.0; }
    if (s <= 0.0) { return 0.0; }
    return 1.0 - min(1.0, (1.0 - b) / s);
}

fn soft1(b: f32, s: f32) -> f32 {
    if (s <= 0.5) {
        return b - (1.0 - 2.0 * s) * b * (1.0 - b);
    }
    var d: f32;
    if (b <= 0.25) {
        d = ((16.0 * b - 12.0) * b + 4.0) * b;
    } else {
        d = sqrt(b);
    }
    return b + (2.0 * s - 1.0) * (d - b);
}

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.3, 0.59, 0.11));
}

fn clip_color(c: vec3<f32>) -> vec3<f32> {
    let l = lum(c);
    let n = min(c.r, min(c.g, c.b));
    let x = max(c.r, max(c.g, c.b));
    var o = c;
    if (n < 0.0) {
        o = l + (o - l) * l / max(l - n, 1e-6);
    }
    if (x > 1.0) {
        o = l + (o - l) * (1.0 - l) / max(x - l, 1e-6);
    }
    return o;
}

fn set_lum(c: vec3<f32>, l: f32) -> vec3<f32> {
    return clip_color(c + (l - lum(c)));
}

fn sat(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
}

fn set_sat(c: vec3<f32>, s: f32) -> vec3<f32> {
    let mx = max(c.r, max(c.g, c.b));
    let mn = min(c.r, min(c.g, c.b));
    if (mx <= mn) {
        return vec3<f32>(0.0);
    }
    return (c - mn) * s / (mx - mn);
}

fn blend_pixels(s: vec4<f32>, d: vec4<f32>, mode: u32) -> vec4<f32> {
    if (mode == 16u) {
        return min(s + d, vec4<f32>(1.0));
    }
    let sa = s.a;
    let da = d.a;
    let cs = select(vec3<f32>(0.0), s.rgb / max(sa, 1e-6), sa > 0.0);
    let cb = select(vec3<f32>(0.0), d.rgb / max(da, 1e-6), da > 0.0);
    var b = cs;
    switch mode {
        case 1u: { b = cb * cs; }
        case 2u: { b = cb + cs - cb * cs; }
        case 3u: { b = hard_light(cs, cb); }
        case 4u: { b = min(cb, cs); }
        case 5u: { b = max(cb, cs); }
        case 6u: { b = vec3<f32>(dodge1(cb.r, cs.r), dodge1(cb.g, cs.g), dodge1(cb.b, cs.b)); }
        case 7u: { b = vec3<f32>(burn1(cb.r, cs.r), burn1(cb.g, cs.g), burn1(cb.b, cs.b)); }
        case 8u: { b = hard_light(cb, cs); }
        case 9u: { b = vec3<f32>(soft1(cb.r, cs.r), soft1(cb.g, cs.g), soft1(cb.b, cs.b)); }
        case 10u: { b = abs(cb - cs); }
        case 11u: { b = cb + cs - 2.0 * cb * cs; }
        case 12u: { b = set_lum(set_sat(cs, sat(cb)), lum(cb)); }
        case 13u: { b = set_lum(set_sat(cb, sat(cs)), lum(cb)); }
        case 14u: { b = set_lum(cs, lum(cb)); }
        case 15u: { b = set_lum(cb, lum(cs)); }
        default: {}
    }
    let rgb = s.rgb * (1.0 - da) + d.rgb * (1.0 - sa) + sa * da * clamp(b, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(rgb, sa + da * (1.0 - sa));
}
