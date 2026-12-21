// GPU raster for Canvas 2D. Every primitive is one instanced quad; the fragment stage decides
// coverage per pixel centre (hard edges, no antialiasing, like the CPU raster) and evaluates paint.
// `data` holds paints, clip regions and shape spans; offset 0 means "none".

struct Frame { size: vec2<f32>, pad: vec2<f32> };
@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> data: array<u32>;
@group(1) @binding(0) var src_tex: texture_2d<f32>;
@group(1) @binding(1) var dst_tex: texture_2d<f32>; // snapshot for blend modes that read the canvas

const FILL: u32 = 0u;
const ELLIPSE: u32 = 1u;
const IMAGE: u32 = 2u;        // straight alpha
const IMAGE_PREMUL: u32 = 3u; // canvases
const GLYPH_MASK: u32 = 4u;
const GLYPH_COLOR: u32 = 5u;
const SHAPE: u32 = 6u;
const SHADOW: u32 = 7u;       // box-blurred region
const CAPSULE: u32 = 8u;
const SHADOW_PAINT: u32 = 0x100u; // colour from the instance, alpha also scaled by the paint

struct VIn {
    @location(0) o: vec2<f32>,
    @location(1) u: vec2<f32>,
    @location(2) v: vec2<f32>,
    @location(3) src: vec4<f32>,
    @location(4) color: vec4<f32>,
    @location(5) m: vec4<u32>, // kind | flags | blend << 16, paint, clip, shape
};
struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) src: vec4<f32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
    @location(3) @interpolate(flat) m: vec4<u32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, i: VIn) -> VOut {
    let c = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let p = i.o + i.u * c.x + i.v * c.y;
    var o: VOut;
    o.pos = vec4<f32>(p.x / frame.size.x * 2.0 - 1.0, 1.0 - p.y / frame.size.y * 2.0, 0.0, 1.0);
    o.local = c;
    o.src = i.src;
    o.color = i.color;
    o.m = i.m;
    return o;
}

fn f(i: u32) -> f32 { return bitcast<f32>(data[i]); }
fn s(i: u32) -> i32 { return bitcast<i32>(data[i]); }

// Region record: x0 y0 x1 y1, row-table offset (0 = solid rectangle).
fn inside(at: u32, p: vec2<i32>) -> bool {
    let lo = vec2<i32>(s(at), s(at + 1u));
    let hi = vec2<i32>(s(at + 2u), s(at + 3u));
    if (any(p < lo) || any(p >= hi)) { return false; }
    let rows = data[at + 4u];
    if (rows == 0u) { return true; }
    let r = rows + u32(p.y - lo.y);
    let end = data[r + 1u];
    // The first span that ends after the pixel decides.
    var i = data[r];
    var stop = end;
    for (var k = 0u; k < 16u && i < stop; k = k + 1u) {
        let mid = (i + stop) / 2u;
        if (p.x >= i32(data[mid] >> 16u)) { i = mid + 1u; } else { stop = mid; }
    }
    return i < end && p.x >= i32(data[i] & 0xffffu);
}

// Covered pixels of row `y` within [a, b), rows and columns clamped into the coverage box.
fn row_sum(at: u32, y: i32, a: i32, b: i32, box: vec4<i32>) -> f32 {
    let yy = clamp(y, box.y, box.w - 1);
    var n = 0;
    if (a < box.x && inside(at, vec2<i32>(box.x, yy))) { n = n + min(b, box.x) - a; }
    if (b > box.z && inside(at, vec2<i32>(box.z - 1, yy))) { n = n + b - max(a, box.z); }
    let y0 = s(at + 1u);
    if (yy < y0 || yy >= s(at + 3u)) { return f32(n); }
    let rows = data[at + 4u];
    if (rows == 0u) {
        return f32(n + max(0, min(b, s(at + 2u)) - max(a, s(at))));
    }
    let r = rows + u32(yy - y0);
    let end = data[r + 1u];
    for (var i = data[r]; i < end; i = i + 1u) {
        let x0 = i32(data[i] & 0xffffu);
        if (x0 >= b) { break; }
        n = n + max(0, min(b, i32(data[i] >> 16u)) - max(a, x0));
    }
    return f32(n);
}

// Shadow record: coverage box x0 y0 x1 y1, region offset.
fn shadow_cov(at: u32, p: vec2<i32>, r: i32) -> f32 {
    let box = vec4<i32>(s(at), s(at + 1u), s(at + 2u), s(at + 3u));
    if (any(p < box.xy) || any(p >= box.zw)) { return 0.0; }
    let region = data[at + 4u];
    var sum = 0.0;
    if (data[region + 4u] == 0u) {
        // Every covered row of a rectangle is the same, so the column sum has a closed form.
        let one = row_sum(region, clamp(s(region + 1u), box.y, box.w - 1), p.x - r, p.x + r + 1, box);
        let y0 = s(region + 1u);
        let y1 = s(region + 3u);
        var n = max(0, min(p.y + r + 1, y1) - max(p.y - r, y0));
        if (y0 <= box.y) { n = n + max(0, box.y - (p.y - r)); }
        if (y1 >= box.w) { n = n + max(0, p.y + r + 1 - box.w); }
        sum = one * f32(n);
    } else {
        for (var y = p.y - r; y <= p.y + r; y = y + 1) {
            sum = sum + row_sum(region, y, p.x - r, p.x + r + 1, box);
        }
    }
    let k = f32(2 * r + 1);
    return sum / (k * k);
}

fn stop_color(at: u32) -> vec4<f32> {
    return vec4<f32>(f(at + 1u), f(at + 2u), f(at + 3u), f(at + 4u));
}

// Paint record: kind (1 linear, 2 radial, 3 conic), stop count, device-to-user matrix (6),
// parameters (6), then offset + straight RGBA per stop.
fn paint_at(at: u32, d: vec2<f32>) -> vec4<f32> {
    let u = vec2<f32>(
        f(at + 2u) * d.x + f(at + 4u) * d.y + f(at + 6u),
        f(at + 3u) * d.x + f(at + 5u) * d.y + f(at + 7u),
    );
    let a = vec4<f32>(f(at + 8u), f(at + 9u), f(at + 10u), f(at + 11u));
    let b = vec2<f32>(f(at + 12u), f(at + 13u));
    let n = data[at + 1u];
    let stops = at + 14u;
    let kind = data[at];
    var t = 0.0;
    if (kind == 1u) {
        let v = a.zw - a.xy;
        t = clamp(dot(u - a.xy, v) / max(dot(v, v), 1e-12), 0.0, 1.0);
    } else if (kind == 2u) {
        t = radial_t(a, b, u);
    } else {
        // Written as atan2(x, y) so the quarter turn costs no extra precision.
        let q = u - a.xy;
        t = (1.57079632679 - atan2(q.y, q.x) - a.z) / 6.28318530718;
        t = t - floor(t);
    }
    // The number of stops before `t`. Keep the constant bound and the single exit: a loop over the
    // stops that returned from its body hung the GPU (NVIDIA, Vulkan) in batches with solid fills.
    let first = f(stops);
    var i = 0u;
    var hi = n;
    for (var k = 0u; k < 16u && i < hi; k = k + 1u) {
        let mid = (i + hi) / 2u;
        if (t > f(stops + mid * 5u)) { i = mid + 1u; } else { hi = mid; }
    }
    let last = stops + (n - 1u) * 5u;
    let p = stops + (max(i, 1u) - 1u) * 5u;
    var q = min(p + select(5u, 0u, i == 0u), last);
    let base = f(p);
    var span = f(q) - base;
    if (i >= n && kind == 3u) {
        // The seam: the last stop runs on into the first.
        q = stops;
        span = 1.0 - base + first;
    }
    var mixed = 1.0;
    if (span > 0.0) { mixed = clamp((t - base) / span, 0.0, 1.0); }
    return mix(stop_color(p), stop_color(q), mixed);
}

fn radial_t(a: vec4<f32>, r1: vec2<f32>, u: vec2<f32>) -> f32 {
    // a = x0 y0 r0 x1, r1 = y1 r1
    let d = vec2<f32>(a.w - a.x, r1.x - a.y);
    let dr = r1.y - a.z;
    let q = u - a.xy;
    let qa = dot(d, d) - dr * dr;
    let qb = -2.0 * (dot(q, d) + a.z * dr);
    let qc = dot(q, q) - a.z * a.z;
    if (abs(qa) < 1e-12) {
        if (abs(qb) < 1e-12) { return select(1.0, 0.0, qc <= 0.0); }
        return clamp(-qc / qb, 0.0, 1.0);
    }
    let disc = qb * qb - 4.0 * qa * qc;
    if (disc < 0.0) { return select(1.0, 0.0, qb > 0.0); }
    let root = sqrt(disc);
    return clamp(max((-qb - root) / (2.0 * qa), (-qb + root) / (2.0 * qa)), 0.0, 1.0);
}

// Codes follow `CompositeOp`; only the modes fixed-function blending cannot express reach here.
fn blend1(cb: f32, cs: f32, op: u32) -> f32 {
    switch op {
        case 10u: { return cb * cs; }
        case 12u: { return hard(cs, cb); }
        case 13u: { return min(cb, cs); }
        case 14u: { return max(cb, cs); }
        case 15u: {
            if (cb <= 0.0) { return 0.0; }
            if (cs >= 1.0) { return 1.0; }
            return min(1.0, cb / (1.0 - cs));
        }
        case 16u: {
            if (cb >= 1.0) { return 1.0; }
            if (cs <= 0.0) { return 0.0; }
            return 1.0 - min(1.0, (1.0 - cb) / cs);
        }
        case 17u: { return hard(cb, cs); }
        case 18u: {
            if (cs <= 0.5) { return cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb); }
            var d = sqrt(cb);
            if (cb <= 0.25) { d = ((16.0 * cb - 12.0) * cb + 4.0) * cb; }
            return cb + (2.0 * cs - 1.0) * (d - cb);
        }
        case 19u: { return abs(cb - cs); }
        default: { return cs; }
    }
}

fn hard(cb: f32, cs: f32) -> f32 {
    if (cs <= 0.5) { return 2.0 * cb * cs; }
    return 1.0 - 2.0 * (1.0 - cb) * (1.0 - cs);
}

@fragment
fn fs_main(v: VOut) -> @location(0) vec4<f32> {
    let px = vec2<i32>(floor(v.pos.xy));
    let kind = v.m.x & 0xffu;
    if (v.m.z != 0u && !inside(v.m.z, px)) { discard; }
    var c = v.color;
    var skip_clear = false; // a transparent source pixel leaves the canvas alone
    if (kind == IMAGE || kind == IMAGE_PREMUL || kind == GLYPH_MASK || kind == GLYPH_COLOR) {
        let at = v.src.xy + v.local * v.src.zw;
        // Interpolation can place the first covered pixel just below texel zero.
        // Use the same rounding allowance there as at interior texel boundaries.
        let rounded = at + 1.0 / 1024.0;
        let size = vec2<i32>(textureDimensions(src_tex));
        if (any(rounded < vec2<f32>(0.0)) || any(at >= vec2<f32>(size))) { discard; }
        var t = textureLoad(src_tex, min(vec2<i32>(rounded), size - 1), 0);
        if (kind == GLYPH_MASK) {
            if (v.m.y != 0u) { c = paint_at(v.m.y, v.pos.xy) * vec4<f32>(1.0, 1.0, 1.0, c.a); }
            c.a = c.a * t.a;
        } else {
            if (kind != IMAGE && t.a > 0.0) { t = vec4<f32>(t.rgb / t.a, t.a); }
            c = c * t;
        }
        skip_clear = true;
    } else {
        let shift = v.src.zw;
        let cell = px - vec2<i32>(shift);
        if (kind == ELLIPSE) {
            let q = v.local * 2.0 - 1.0;
            let d = dot(q, q);
            if (d > 1.0 || d < v.src.x) { discard; }
        } else if (kind == SHAPE) {
            if (!inside(v.m.w, cell)) { discard; }
        } else if (kind == CAPSULE) {
            let half = v.src.y;
            let q = v.local * vec2<f32>(v.src.x + 2.0 * half, 2.0 * half) - half;
            let e = vec2<f32>(q.x - clamp(q.x, 0.0, v.src.x), q.y);
            if (dot(e, e) > half * half) { discard; }
        } else if (kind == SHADOW) {
            c.a = c.a * shadow_cov(v.m.w, cell, i32(v.src.x));
            skip_clear = true;
        }
        if (v.m.y != 0u) {
            let p = paint_at(v.m.y, v.pos.xy - shift);
            if ((v.m.x & SHADOW_PAINT) != 0u) { c.a = c.a * p.a; } else { c = vec4<f32>(p.rgb, p.a * c.a); }
        }
    }
    c.a = clamp(c.a, 0.0, 1.0);
    if (skip_clear && c.a <= 0.0) { discard; }
    let op = (v.m.x >> 16u) & 0xffu;
    let out = vec4<f32>(c.rgb * c.a, c.a);
    if (op == 0u) { return out; }
    let d = textureLoad(dst_tex, px, 0);
    var cb = vec3<f32>(0.0);
    if (d.a > 0.0) { cb = min(d.rgb / d.a, vec3<f32>(1.0)); }
    let mixed = vec3<f32>(blend1(cb.r, c.r, op), blend1(cb.g, c.g, op), blend1(cb.b, c.b, op));
    return vec4<f32>(
        out.rgb * (1.0 - d.a) + d.rgb * (1.0 - c.a) + mixed * c.a * d.a,
        c.a + d.a * (1.0 - c.a),
    );
}
