//! CSS colors. Stored as non-premultiplied sRGB floats in 0..=1.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
    pub const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Color { r, g, b, a }
    }

    pub fn from_u8(r: u8, g: u8, b: u8, a: f32) -> Self {
        Color { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
    }

    pub fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn with_alpha_mul(self, k: f32) -> Color {
        Color { a: self.a * k, ..self }
    }

    pub fn lerp(self, other: Color, t: f32) -> Color {
        // Interpolate in premultiplied space like CSS Color 4 does for sRGB.
        let pa = self.a;
        let pb = other.a;
        let a = pa + (pb - pa) * t;
        if a <= 0.0 {
            return Color::TRANSPARENT;
        }
        let mix = |x: f32, y: f32| (x * pa + (y * pb - x * pa) * t) / a;
        Color { r: mix(self.r, other.r), g: mix(self.g, other.g), b: mix(self.b, other.b), a }
    }

    pub fn is_transparent(self) -> bool {
        self.a <= 0.0
    }

    /// Parse any supported CSS color. `current` resolves `currentcolor`.
    ///
    /// Supported: hex (3/4/6/8 digits), every CSS named colour, `transparent`, `currentcolor`,
    /// `rgb()`/`rgba()`, `hsl()`/`hsla()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`,
    /// `color(srgb | srgb-linear | display-p3 | xyz | xyz-d65 | xyz-d50 ...)` and
    /// `color-mix(in <space> [<hue> hue], <color> [<pct>], <color> [<pct>])`. Both comma and
    /// space/slash syntaxes are accepted and `none` components read as zero. Colours outside
    /// sRGB are gamut-mapped: `oklch`/`oklab` reduce chroma (keeping lightness and hue, as CSS
    /// Color 4 recommends) and the other wide-gamut forms clip.
    pub fn parse(input: &str, current: Color) -> Option<Color> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }
        let lower = s.to_ascii_lowercase();
        if lower == "currentcolor" {
            return Some(current);
        }
        if lower == "transparent" {
            return Some(Color::TRANSPARENT);
        }
        if let Some(hex) = lower.strip_prefix('#') {
            return parse_hex(hex);
        }
        if let Some(open) = lower.find('(') {
            let name = lower[..open].trim();
            if !lower.ends_with(')') {
                return None;
            }
            let args = &lower[open + 1..lower.len() - 1];
            return match name {
                "rgb" | "rgba" => parse_rgb(args),
                "hsl" | "hsla" => parse_hsl(args),
                "hwb" => parse_hwb(args),
                "lab" => parse_lab(args, false),
                "lch" => parse_lab(args, true),
                "oklab" => parse_oklab(args, false),
                "oklch" => parse_oklab(args, true),
                "color" => parse_color_fn(args),
                "color-mix" => parse_color_mix(args, current),
                _ => None,
            };
        }
        named(&lower)
    }

    /// Relative luminance (WCAG 2.x), 0 = black, 1 = white. Alpha is ignored.
    pub fn luminance(self) -> f32 {
        let [r, g, b] = [srgb_to_linear(self.r), srgb_to_linear(self.g), srgb_to_linear(self.b)];
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG contrast ratio between two opaque colours (1..=21).
    pub fn contrast(self, other: Color) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }
}

fn parse_hex(h: &str) -> Option<Color> {
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let d = |i: usize| u8::from_str_radix(&h[i..i + 1].repeat(2), 16).ok();
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        3 => Some(Color::from_u8(d(0)?, d(1)?, d(2)?, 1.0)),
        4 => Some(Color::from_u8(d(0)?, d(1)?, d(2)?, d(3)? as f32 / 255.0)),
        6 => Some(Color::from_u8(p(0)?, p(2)?, p(4)?, 1.0)),
        8 => Some(Color::from_u8(p(0)?, p(2)?, p(4)?, p(6)? as f32 / 255.0)),
        _ => None,
    }
}

fn split_args(args: &str) -> Vec<String> {
    // Split on top-level commas, whitespace and `/`; math functions stay whole and are
    // evaluated to plain components.
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut flush = |cur: &mut String, out: &mut Vec<String>| {
        if !cur.is_empty() {
            let t = std::mem::take(cur);
            out.push(crate::values::math_component(&t).unwrap_or(t));
        }
    };
    for c in args.chars() {
        match c {
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth -= 1;
                cur.push(c);
            }
            c if depth == 0 && (c == ',' || c == '/' || c.is_whitespace()) => flush(&mut cur, &mut out),
            c => cur.push(c),
        }
    }
    flush(&mut cur, &mut out);
    out
}

fn component(p: &str, scale: f32) -> Option<f32> {
    if p == "none" {
        return Some(0.0);
    }
    if let Some(n) = p.strip_suffix('%') {
        n.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v / 100.0)
    } else {
        p.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v / scale)
    }
}

/// A component where `100%` maps to `pct_full` and a bare number is taken as is.
fn ranged(p: &str, pct_full: f32) -> Option<f32> {
    if p == "none" {
        return Some(0.0);
    }
    if let Some(n) = p.strip_suffix('%') {
        n.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v / 100.0 * pct_full)
    } else {
        p.parse::<f32>().ok().filter(|v| v.is_finite())
    }
}

/// A hue in degrees: bare number, `deg`, `rad`, `grad` or `turn`.
fn hue(p: &str) -> Option<f32> {
    if p == "none" {
        return Some(0.0);
    }
    let (num, k) = if let Some(n) = p.strip_suffix("deg") {
        (n, 1.0)
    } else if let Some(n) = p.strip_suffix("grad") {
        (n, 0.9)
    } else if let Some(n) = p.strip_suffix("rad") {
        (n, 180.0 / std::f32::consts::PI)
    } else if let Some(n) = p.strip_suffix("turn") {
        (n, 360.0)
    } else {
        (p, 1.0)
    };
    let v = num.parse::<f32>().ok().filter(|v| v.is_finite())? * k;
    Some(v.rem_euclid(360.0))
}

fn alpha(p: Option<&String>) -> Option<f32> {
    match p {
        None => Some(1.0),
        Some(p) => component(p, 1.0).map(|a| a.clamp(0.0, 1.0)),
    }
}

fn parse_rgb(args: &str) -> Option<Color> {
    let parts = split_args(args);
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let r = component(&parts[0], 255.0)?.clamp(0.0, 1.0);
    let g = component(&parts[1], 255.0)?.clamp(0.0, 1.0);
    let b = component(&parts[2], 255.0)?.clamp(0.0, 1.0);
    Some(Color { r, g, b, a: alpha(parts.get(3))? })
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    let h = h.rem_euclid(360.0) / 360.0;
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0)]
}

fn rgb_to_hsl(c: [f32; 3]) -> [f32; 3] {
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == c[0] {
        (c[1] - c[2]) / d + if c[1] < c[2] { 6.0 } else { 0.0 }
    } else if max == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    [h * 60.0, s, l]
}

fn parse_hsl(args: &str) -> Option<Color> {
    let parts = split_args(args);
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let h = hue(&parts[0])?;
    let s = component(&parts[1], 100.0)?.clamp(0.0, 1.0);
    let l = component(&parts[2], 100.0)?.clamp(0.0, 1.0);
    let [r, g, b] = hsl_to_rgb(h, s, l);
    Some(Color { r, g, b, a: alpha(parts.get(3))? })
}

fn hwb_to_rgb(h: f32, w: f32, bl: f32) -> [f32; 3] {
    if w + bl >= 1.0 {
        let gray = w / (w + bl);
        return [gray; 3];
    }
    let base = hsl_to_rgb(h, 1.0, 0.5);
    base.map(|c| c * (1.0 - w - bl) + w)
}

fn parse_hwb(args: &str) -> Option<Color> {
    let parts = split_args(args);
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let h = hue(&parts[0])?;
    let w = component(&parts[1], 100.0)?.clamp(0.0, 1.0);
    let bl = component(&parts[2], 100.0)?.clamp(0.0, 1.0);
    let [r, g, b] = hwb_to_rgb(h, w, bl);
    Some(Color { r, g, b, a: alpha(parts.get(3))? })
}

// ----- colour spaces ---------------------------------------------------------------------------

pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.04045 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    v.copysign(c)
}

pub(crate) fn linear_to_srgb(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    v.copysign(c)
}

fn mat3(m: &[f32; 9], v: [f32; 3]) -> [f32; 3] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
        m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
    ]
}

const XYZ65_TO_LRGB: [f32; 9] = [
    3.240_97, -1.537_383_2, -0.498_610_76, //
    -0.969_243_6, 1.875_967_5, 0.041_555_06, //
    0.055_630_08, -0.203_976_96, 1.056_971_5,
];
const LRGB_TO_XYZ65: [f32; 9] = [
    0.412_390_8, 0.357_584_33, 0.180_480_8, //
    0.212_639, 0.715_168_65, 0.072_192_32, //
    0.019_330_818, 0.119_194_78, 0.950_532_14,
];
const D50_TO_D65: [f32; 9] = [
    0.955_473_45, -0.023_098_537, 0.063_259_31, //
    -0.028_369_706, 1.009_995_5, 0.021_041_399, //
    0.012_314_002, -0.020_507_697, 1.330_366,
];
const D65_TO_D50: [f32; 9] = [
    1.047_929_8, 0.022_946_793, -0.050_192_26, //
    0.029_627_815, 0.990_434_5, -0.017_073_8, //
    -0.009_243_058, 0.015_055_144, 0.751_874_3,
];
const P3_TO_XYZ65: [f32; 9] = [
    0.486_570_95, 0.265_667_7, 0.198_217_29, //
    0.228_974_56, 0.691_738_5, 0.079_286_91, //
    0.0, 0.045_113_38, 1.043_944_4,
];

fn oklab_to_lrgb([l, a, b]: [f32; 3]) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ]
}

fn lrgb_to_oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

const KAPPA: f32 = 24389.0 / 27.0;
const EPS: f32 = 216.0 / 24389.0;
const D50_WHITE: [f32; 3] = [0.964_22, 1.0, 0.825_21];

fn lab_to_lrgb([l, a, b]: [f32; 3]) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    let finv = |t: f32| if t * t * t > EPS { t * t * t } else { (116.0 * t - 16.0) / KAPPA };
    let y = if l > KAPPA * EPS { fy * fy * fy } else { l / KAPPA };
    let xyz50 = [finv(fx) * D50_WHITE[0], y * D50_WHITE[1], finv(fz) * D50_WHITE[2]];
    mat3(&XYZ65_TO_LRGB, mat3(&D50_TO_D65, xyz50))
}

fn lrgb_to_lab(c: [f32; 3]) -> [f32; 3] {
    let xyz = mat3(&D65_TO_D50, mat3(&LRGB_TO_XYZ65, c));
    let f = |t: f32| if t > EPS { t.cbrt() } else { (KAPPA * t + 16.0) / 116.0 };
    let [fx, fy, fz] = [f(xyz[0] / D50_WHITE[0]), f(xyz[1] / D50_WHITE[1]), f(xyz[2] / D50_WHITE[2])];
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn to_polar([l, a, b]: [f32; 3]) -> [f32; 3] {
    let c = (a * a + b * b).sqrt();
    let h = if c < 1e-5 { 0.0 } else { b.atan2(a).to_degrees().rem_euclid(360.0) };
    [l, c, h]
}

fn from_polar([l, c, h]: [f32; 3]) -> [f32; 3] {
    let r = h.to_radians();
    [l, c * r.cos(), c * r.sin()]
}

fn in_gamut(c: [f32; 3]) -> bool {
    c.iter().all(|v| (-1e-4..=1.0001).contains(v))
}

fn from_linear(c: [f32; 3], a: f32) -> Color {
    let s = c.map(|v| linear_to_srgb(v).clamp(0.0, 1.0));
    Color { r: s[0], g: s[1], b: s[2], a: a.clamp(0.0, 1.0) }
}

/// OKLCH → sRGB with the CSS Color 4 gamut-mapping algorithm: a binary search on chroma that
/// stops as soon as the clipped colour is within one just-noticeable difference (ΔEOK 0.02).
/// Slightly-out-of-gamut colours therefore match a browser's clipped rendering, while strongly
/// out-of-gamut ones keep their lightness and hue instead of shifting toward a primary.
fn oklch_to_color(lch: [f32; 3], a: f32) -> Color {
    const JND: f32 = 0.02;
    let l = lch[0];
    if l >= 1.0 {
        return Color { r: 1.0, g: 1.0, b: 1.0, a };
    }
    if l <= 0.0 {
        return Color { r: 0.0, g: 0.0, b: 0.0, a };
    }
    let rgb = oklab_to_lrgb(from_polar(lch));
    if in_gamut(rgb) {
        return from_linear(rgb, a);
    }
    let clip = |c: [f32; 3]| c.map(|v| v.clamp(0.0, 1.0));
    let delta = |x: [f32; 3], y: [f32; 3]| {
        let (p, q) = (lrgb_to_oklab(x), lrgb_to_oklab(y));
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
    };
    let mut clipped = clip(rgb);
    if delta(clipped, rgb) < JND {
        return from_linear(clipped, a);
    }
    let (mut lo, mut hi) = (0.0f32, lch[1]);
    let mut min_in_gamut = true;
    while hi - lo > 1e-4 {
        let mid = (lo + hi) * 0.5;
        let cur = oklab_to_lrgb(from_polar([l, mid, lch[2]]));
        if min_in_gamut && in_gamut(cur) {
            lo = mid;
            continue;
        }
        clipped = clip(cur);
        let e = delta(clipped, cur);
        if e < JND {
            if JND - e < 1e-4 {
                break;
            }
            min_in_gamut = false;
            lo = mid;
        } else {
            hi = mid;
        }
    }
    from_linear(clipped, a)
}

/// `lab()` / `lch()` (CIE, D50). `100%` = 100 for L, 125 for a/b, 150 for C.
fn parse_lab(args: &str, polar: bool) -> Option<Color> {
    let parts = split_args(args);
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let l = ranged(&parts[0], 100.0)?.clamp(0.0, 100.0);
    let lab = if polar {
        let c = ranged(&parts[1], 150.0)?.max(0.0);
        from_polar([l, c, hue(&parts[2])?])
    } else {
        [l, ranged(&parts[1], 125.0)?, ranged(&parts[2], 125.0)?]
    };
    Some(from_linear(lab_to_lrgb(lab), alpha(parts.get(3))?))
}

/// `oklab()` / `oklch()`. `100%` = 1 for L, 0.4 for a/b and C.
fn parse_oklab(args: &str, polar: bool) -> Option<Color> {
    let parts = split_args(args);
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let l = ranged(&parts[0], 1.0)?.clamp(0.0, 1.0);
    let a = alpha(parts.get(3))?;
    let lch = if polar {
        [l, ranged(&parts[1], 0.4)?.max(0.0), hue(&parts[2])?]
    } else {
        to_polar([l, ranged(&parts[1], 0.4)?, ranged(&parts[2], 0.4)?])
    };
    Some(oklch_to_color(lch, a))
}

/// `color(<space> c1 c2 c3 [/ a])` for the predefined RGB and XYZ spaces.
fn parse_color_fn(args: &str) -> Option<Color> {
    let parts = split_args(args);
    if parts.len() < 4 || parts.len() > 5 {
        return None;
    }
    let space = parts[0].as_str();
    let v = [component(&parts[1], 1.0)?, component(&parts[2], 1.0)?, component(&parts[3], 1.0)?];
    let a = alpha(parts.get(4))?;
    let lin = match space {
        "srgb" => v.map(srgb_to_linear),
        "srgb-linear" => v,
        "display-p3" => mat3(&XYZ65_TO_LRGB, mat3(&P3_TO_XYZ65, v.map(srgb_to_linear))),
        "xyz" | "xyz-d65" => mat3(&XYZ65_TO_LRGB, v),
        "xyz-d50" => mat3(&XYZ65_TO_LRGB, mat3(&D50_TO_D65, v)),
        _ => return None,
    };
    Some(from_linear(lin, a))
}

#[derive(Clone, Copy, PartialEq)]
enum MixSpace {
    Srgb,
    SrgbLinear,
    Oklab,
    Oklch,
    Lab,
    Lch,
    Hsl,
    Hwb,
}

#[derive(Clone, Copy)]
enum HueMethod {
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

impl MixSpace {
    fn polar(self) -> bool {
        matches!(self, MixSpace::Oklch | MixSpace::Lch | MixSpace::Hsl | MixSpace::Hwb)
    }
    /// Index of the hue channel for polar spaces.
    fn hue_index(self) -> usize {
        match self {
            MixSpace::Hsl | MixSpace::Hwb => 0,
            _ => 2,
        }
    }
    fn to(self, c: Color) -> [f32; 3] {
        let srgb = [c.r, c.g, c.b];
        let lin = srgb.map(srgb_to_linear);
        match self {
            MixSpace::Srgb => srgb,
            MixSpace::SrgbLinear => lin,
            MixSpace::Oklab => lrgb_to_oklab(lin),
            MixSpace::Oklch => to_polar(lrgb_to_oklab(lin)),
            MixSpace::Lab => lrgb_to_lab(lin),
            MixSpace::Lch => to_polar(lrgb_to_lab(lin)),
            MixSpace::Hsl => rgb_to_hsl(srgb),
            MixSpace::Hwb => {
                let [h, _, _] = rgb_to_hsl(srgb);
                let w = srgb[0].min(srgb[1]).min(srgb[2]);
                let bl = 1.0 - srgb[0].max(srgb[1]).max(srgb[2]);
                [h, w, bl]
            }
        }
    }
    fn from(self, v: [f32; 3], a: f32) -> Color {
        match self {
            MixSpace::Srgb => Color { r: v[0].clamp(0.0, 1.0), g: v[1].clamp(0.0, 1.0), b: v[2].clamp(0.0, 1.0), a },
            MixSpace::SrgbLinear => from_linear(v, a),
            MixSpace::Oklab => oklch_to_color(to_polar(v), a),
            MixSpace::Oklch => oklch_to_color(v, a),
            MixSpace::Lab => from_linear(lab_to_lrgb(v), a),
            MixSpace::Lch => from_linear(lab_to_lrgb(from_polar(v)), a),
            MixSpace::Hsl => {
                let [r, g, b] = hsl_to_rgb(v[0], v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0));
                Color { r, g, b, a }
            }
            MixSpace::Hwb => {
                let [r, g, b] = hwb_to_rgb(v[0], v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0));
                Color { r, g, b, a }
            }
        }
    }
}

/// Interpolate two colours in `space` (premultiplied, CSS Color 4), `t` = weight of `b`.
fn mix_in(space: MixSpace, method: HueMethod, a: Color, b: Color, t: f32) -> Color {
    let (mut va, mut vb) = (space.to(a), space.to(b));
    let alpha = a.a + (b.a - a.a) * t;
    if space.polar() {
        let hi = space.hue_index();
        // An achromatic endpoint has no hue: take the other colour's.
        let chroma = |v: [f32; 3], c: Color| match space {
            MixSpace::Hsl => v[1] < 1e-4 || c.r == c.g && c.g == c.b,
            MixSpace::Hwb => v[1] + v[2] >= 0.9999,
            _ => v[1] < 1e-4,
        };
        if chroma(va, a) && !chroma(vb, b) {
            va[hi] = vb[hi];
        } else if chroma(vb, b) && !chroma(va, a) {
            vb[hi] = va[hi];
        }
        let (h1, mut h2) = (va[hi], vb[hi]);
        let d = h2 - h1;
        match method {
            HueMethod::Shorter => {
                if d > 180.0 {
                    h2 -= 360.0
                } else if d < -180.0 {
                    h2 += 360.0
                }
            }
            HueMethod::Longer => {
                if (0.0..180.0).contains(&d) {
                    h2 -= 360.0
                } else if (-180.0..=0.0).contains(&d) {
                    h2 += 360.0
                }
            }
            HueMethod::Increasing => {
                if d < 0.0 {
                    h2 += 360.0
                }
            }
            HueMethod::Decreasing => {
                if d > 0.0 {
                    h2 -= 360.0
                }
            }
        }
        vb[hi] = h2;
    }
    if alpha <= 0.0 {
        return Color::TRANSPARENT;
    }
    let mut out = [0.0f32; 3];
    for k in 0..3 {
        let hue_channel = space.polar() && k == space.hue_index();
        out[k] = if hue_channel {
            (va[k] + (vb[k] - va[k]) * t).rem_euclid(360.0)
        } else {
            (va[k] * a.a + (vb[k] * b.a - va[k] * a.a) * t) / alpha
        };
    }
    space.from(out, alpha)
}

/// `color-mix(in <space> [<method> hue], <c1> [<p1>], <c2> [<p2>])`.
fn parse_color_mix(args: &str, current: Color) -> Option<Color> {
    let parts = crate::selector::split_top_level(args, ',');
    if parts.len() != 3 {
        return None;
    }
    let head: Vec<&str> = parts[0].split_whitespace().collect();
    if head.first() != Some(&"in") {
        return None;
    }
    let space = match *head.get(1)? {
        "srgb" => MixSpace::Srgb,
        "srgb-linear" | "xyz" | "xyz-d65" | "xyz-d50" => MixSpace::SrgbLinear,
        "oklab" => MixSpace::Oklab,
        "oklch" => MixSpace::Oklch,
        "lab" => MixSpace::Lab,
        "lch" => MixSpace::Lch,
        "hsl" => MixSpace::Hsl,
        "hwb" => MixSpace::Hwb,
        "display-p3" | "a98-rgb" | "prophoto-rgb" | "rec2020" => MixSpace::SrgbLinear,
        _ => return None,
    };
    let method = match (head.get(2).copied(), head.get(3).copied()) {
        (None, _) => HueMethod::Shorter,
        (Some(m), Some("hue")) if head.len() == 4 && space.polar() => match m {
            "shorter" => HueMethod::Shorter,
            "longer" => HueMethod::Longer,
            "increasing" => HueMethod::Increasing,
            "decreasing" => HueMethod::Decreasing,
            _ => return None,
        },
        _ => return None,
    };
    // Each operand is `<color> [<percentage>]` in either order.
    let operand = |s: &str| -> Option<(Color, Option<f32>)> {
        let toks = crate::values::split_ws(s);
        match toks.len() {
            1 => Some((Color::parse(&toks[0], current)?, None)),
            2 => {
                let pct = |t: &str| t.strip_suffix('%').and_then(|n| n.trim().parse::<f32>().ok()).filter(|p| (0.0..=100.0).contains(p));
                if let Some(p) = pct(&toks[1]) {
                    Some((Color::parse(&toks[0], current)?, Some(p)))
                } else {
                    Some((Color::parse(&toks[1], current)?, Some(pct(&toks[0])?)))
                }
            }
            _ => None,
        }
    };
    let (c1, p1) = operand(&parts[1])?;
    let (c2, p2) = operand(&parts[2])?;
    let (p1, p2) = match (p1, p2) {
        (None, None) => (50.0, 50.0),
        (Some(a), None) => (a, 100.0 - a),
        (None, Some(b)) => (100.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    let sum = p1 + p2;
    if sum <= 0.0 {
        return None;
    }
    let mut out = mix_in(space, method, c1, c2, p2 / sum);
    if sum < 100.0 {
        out.a *= sum / 100.0;
    }
    Some(out)
}

/// Every CSS named colour (CSS Color 4, 148 keywords).
fn named(name: &str) -> Option<Color> {
    let hex: u32 = match name {
        "aliceblue" => 0xf0f8ff,
        "antiquewhite" => 0xfaebd7,
        "aqua" => 0x00ffff,
        "aquamarine" => 0x7fffd4,
        "azure" => 0xf0ffff,
        "beige" => 0xf5f5dc,
        "bisque" => 0xffe4c4,
        "black" => 0x000000,
        "blanchedalmond" => 0xffebcd,
        "blue" => 0x0000ff,
        "blueviolet" => 0x8a2be2,
        "brown" => 0xa52a2a,
        "burlywood" => 0xdeb887,
        "cadetblue" => 0x5f9ea0,
        "chartreuse" => 0x7fff00,
        "chocolate" => 0xd2691e,
        "coral" => 0xff7f50,
        "cornflowerblue" => 0x6495ed,
        "cornsilk" => 0xfff8dc,
        "crimson" => 0xdc143c,
        "cyan" => 0x00ffff,
        "darkblue" => 0x00008b,
        "darkcyan" => 0x008b8b,
        "darkgoldenrod" => 0xb8860b,
        "darkgray" => 0xa9a9a9,
        "darkgreen" => 0x006400,
        "darkgrey" => 0xa9a9a9,
        "darkkhaki" => 0xbdb76b,
        "darkmagenta" => 0x8b008b,
        "darkolivegreen" => 0x556b2f,
        "darkorange" => 0xff8c00,
        "darkorchid" => 0x9932cc,
        "darkred" => 0x8b0000,
        "darksalmon" => 0xe9967a,
        "darkseagreen" => 0x8fbc8f,
        "darkslateblue" => 0x483d8b,
        "darkslategray" => 0x2f4f4f,
        "darkslategrey" => 0x2f4f4f,
        "darkturquoise" => 0x00ced1,
        "darkviolet" => 0x9400d3,
        "deeppink" => 0xff1493,
        "deepskyblue" => 0x00bfff,
        "dimgray" => 0x696969,
        "dimgrey" => 0x696969,
        "dodgerblue" => 0x1e90ff,
        "firebrick" => 0xb22222,
        "floralwhite" => 0xfffaf0,
        "forestgreen" => 0x228b22,
        "fuchsia" => 0xff00ff,
        "gainsboro" => 0xdcdcdc,
        "ghostwhite" => 0xf8f8ff,
        "gold" => 0xffd700,
        "goldenrod" => 0xdaa520,
        "gray" => 0x808080,
        "green" => 0x008000,
        "greenyellow" => 0xadff2f,
        "grey" => 0x808080,
        "honeydew" => 0xf0fff0,
        "hotpink" => 0xff69b4,
        "indianred" => 0xcd5c5c,
        "indigo" => 0x4b0082,
        "ivory" => 0xfffff0,
        "khaki" => 0xf0e68c,
        "lavender" => 0xe6e6fa,
        "lavenderblush" => 0xfff0f5,
        "lawngreen" => 0x7cfc00,
        "lemonchiffon" => 0xfffacd,
        "lightblue" => 0xadd8e6,
        "lightcoral" => 0xf08080,
        "lightcyan" => 0xe0ffff,
        "lightgoldenrodyellow" => 0xfafad2,
        "lightgray" => 0xd3d3d3,
        "lightgreen" => 0x90ee90,
        "lightgrey" => 0xd3d3d3,
        "lightpink" => 0xffb6c1,
        "lightsalmon" => 0xffa07a,
        "lightseagreen" => 0x20b2aa,
        "lightskyblue" => 0x87cefa,
        "lightslategray" => 0x778899,
        "lightslategrey" => 0x778899,
        "lightsteelblue" => 0xb0c4de,
        "lightyellow" => 0xffffe0,
        "lime" => 0x00ff00,
        "limegreen" => 0x32cd32,
        "linen" => 0xfaf0e6,
        "magenta" => 0xff00ff,
        "maroon" => 0x800000,
        "mediumaquamarine" => 0x66cdaa,
        "mediumblue" => 0x0000cd,
        "mediumorchid" => 0xba55d3,
        "mediumpurple" => 0x9370db,
        "mediumseagreen" => 0x3cb371,
        "mediumslateblue" => 0x7b68ee,
        "mediumspringgreen" => 0x00fa9a,
        "mediumturquoise" => 0x48d1cc,
        "mediumvioletred" => 0xc71585,
        "midnightblue" => 0x191970,
        "mintcream" => 0xf5fffa,
        "mistyrose" => 0xffe4e1,
        "moccasin" => 0xffe4b5,
        "navajowhite" => 0xffdead,
        "navy" => 0x000080,
        "oldlace" => 0xfdf5e6,
        "olive" => 0x808000,
        "olivedrab" => 0x6b8e23,
        "orange" => 0xffa500,
        "orangered" => 0xff4500,
        "orchid" => 0xda70d6,
        "palegoldenrod" => 0xeee8aa,
        "palegreen" => 0x98fb98,
        "paleturquoise" => 0xafeeee,
        "palevioletred" => 0xdb7093,
        "papayawhip" => 0xffefd5,
        "peachpuff" => 0xffdab9,
        "peru" => 0xcd853f,
        "pink" => 0xffc0cb,
        "plum" => 0xdda0dd,
        "powderblue" => 0xb0e0e6,
        "purple" => 0x800080,
        "rebeccapurple" => 0x663399,
        "red" => 0xff0000,
        "rosybrown" => 0xbc8f8f,
        "royalblue" => 0x4169e1,
        "saddlebrown" => 0x8b4513,
        "salmon" => 0xfa8072,
        "sandybrown" => 0xf4a460,
        "seagreen" => 0x2e8b57,
        "seashell" => 0xfff5ee,
        "sienna" => 0xa0522d,
        "silver" => 0xc0c0c0,
        "skyblue" => 0x87ceeb,
        "slateblue" => 0x6a5acd,
        "slategray" => 0x708090,
        "slategrey" => 0x708090,
        "snow" => 0xfffafa,
        "springgreen" => 0x00ff7f,
        "steelblue" => 0x4682b4,
        "tan" => 0xd2b48c,
        "teal" => 0x008080,
        "thistle" => 0xd8bfd8,
        "tomato" => 0xff6347,
        "turquoise" => 0x40e0d0,
        "violet" => 0xee82ee,
        "wheat" => 0xf5deb3,
        "white" => 0xffffff,
        "whitesmoke" => 0xf5f5f5,
        "yellow" => 0xffff00,
        "yellowgreen" => 0x9acd32,
        _ => return None,
    };
    Some(Color::from_u8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_forms() {
        assert_eq!(Color::parse("#fff", Color::BLACK), Some(Color::WHITE));
        assert_eq!(Color::parse("#ff0000", Color::BLACK), Some(Color::from_u8(255, 0, 0, 1.0)));
        let c = Color::parse("#00000080", Color::BLACK).unwrap();
        assert!((c.a - 128.0 / 255.0).abs() < 1e-4);
    }

    #[test]
    fn functional_forms() {
        let c = Color::parse("rgba(255, 0, 0, 0.5)", Color::BLACK).unwrap();
        assert_eq!((c.r, c.a), (1.0, 0.5));
        let c = Color::parse("rgb(0 128 255 / 50%)", Color::BLACK).unwrap();
        assert!((c.b - 1.0).abs() < 1e-6 && (c.a - 0.5).abs() < 1e-6);
        let c = Color::parse("hsl(120, 100%, 50%)", Color::BLACK).unwrap();
        assert!(c.g > 0.99 && c.r < 0.01);
    }

    #[test]
    fn keywords() {
        let cur = Color::from_u8(1, 2, 3, 1.0);
        assert_eq!(Color::parse("currentColor", cur), Some(cur));
        assert_eq!(Color::parse("TRANSPARENT", cur), Some(Color::TRANSPARENT));
        assert_eq!(Color::parse("nope", cur), None);
    }

    fn close(c: Color, r: u8, g: u8, b: u8) -> bool {
        let d = |x: f32, y: u8| (x * 255.0 - y as f32).abs() <= 1.5;
        d(c.r, r) && d(c.g, g) && d(c.b, b)
    }

    #[test]
    fn named_colours_complete() {
        assert!(close(Color::parse("cornflowerblue", Color::BLACK).unwrap(), 100, 149, 237));
        assert!(close(Color::parse("PapayaWhip", Color::BLACK).unwrap(), 255, 239, 213));
        assert!(close(Color::parse("darkslategrey", Color::BLACK).unwrap(), 47, 79, 79));
    }

    #[test]
    fn oklch_and_oklab() {
        // Reference values from the CSS Color 4 conversion code.
        assert!(close(Color::parse("oklch(62.8% 0.2577 29.23)", Color::BLACK).unwrap(), 255, 0, 0));
        assert!(close(Color::parse("oklch(1 0 0)", Color::BLACK).unwrap(), 255, 255, 255));
        assert!(close(Color::parse("oklab(0.452 -0.0325 -0.3115)", Color::BLACK).unwrap(), 0, 0, 255));
        // Tailwind v4 blue-500.
        let tw = Color::parse("oklch(0.623 0.214 259.815)", Color::BLACK).unwrap();
        assert!(close(tw, 43, 127, 255));
        let a = Color::parse("oklch(70% 0.1 200 / 40%)", Color::BLACK).unwrap();
        assert!((a.a - 0.4).abs() < 1e-5);
        // Out of gamut: chroma is reduced, the result stays valid and keeps its hue family.
        let wide = Color::parse("oklch(0.7 0.5 145)", Color::BLACK).unwrap();
        assert!(wide.g > wide.r && wide.g > wide.b);
        assert!(Color::parse("oklch(none 0.1 30)", Color::BLACK).is_some());
        assert!(Color::parse("oklch(0.5 0.1 0.25turn)", Color::BLACK).is_some());
    }

    #[test]
    fn lab_lch_hwb_and_color_fn() {
        assert!(close(Color::parse("lab(54.29 80.82 69.88)", Color::BLACK).unwrap(), 255, 0, 0));
        assert!(close(Color::parse("lch(54.29 106.84 40.85)", Color::BLACK).unwrap(), 255, 0, 0));
        assert!(close(Color::parse("hwb(120 0% 0%)", Color::BLACK).unwrap(), 0, 255, 0));
        assert!(close(Color::parse("hwb(0 50% 50%)", Color::BLACK).unwrap(), 128, 128, 128));
        assert!(close(Color::parse("color(srgb 1 0.5 0)", Color::BLACK).unwrap(), 255, 128, 0));
        assert!(close(Color::parse("color(display-p3 1 1 1)", Color::BLACK).unwrap(), 255, 255, 255));
        assert!(close(Color::parse("hsl(0.5turn 100% 50%)", Color::BLACK).unwrap(), 0, 255, 255));
    }

    #[test]
    fn color_mix() {
        let m = Color::parse("color-mix(in srgb, red, blue)", Color::BLACK).unwrap();
        assert!(close(m, 128, 0, 128));
        let m = Color::parse("color-mix(in srgb, red 25%, blue)", Color::BLACK).unwrap();
        assert!(close(m, 64, 0, 191));
        // Mixing with transparent fades (premultiplied interpolation keeps the hue).
        let m = Color::parse("color-mix(in oklab, #3366ff 40%, transparent)", Color::BLACK).unwrap();
        assert!((m.a - 0.4).abs() < 1e-4 && close(m, 0x33, 0x66, 0xff));
        // Percentages summing below 100% scale alpha.
        let m = Color::parse("color-mix(in srgb, red 30%, blue 30%)", Color::BLACK).unwrap();
        assert!((m.a - 0.6).abs() < 1e-4);
        // Polar mixing goes the short way round the hue circle and nests.
        assert!(Color::parse("color-mix(in oklch longer hue, red, color-mix(in lab, white, black))", Color::BLACK).is_some());
        let w = Color::parse("color-mix(in oklch, white 50%, black)", Color::BLACK).unwrap();
        assert!((w.r - w.g).abs() < 1e-3 && (w.g - w.b).abs() < 1e-3);
        assert_eq!(Color::parse("color-mix(red, blue)", Color::BLACK), None);
        let cur = Color::from_u8(255, 0, 0, 1.0);
        assert!(close(Color::parse("color-mix(in srgb, currentColor 50%, white)", cur).unwrap(), 255, 128, 128));
    }

    #[test]
    fn contrast_ratio() {
        assert!((Color::BLACK.contrast(Color::WHITE) - 21.0).abs() < 0.01);
    }
}

#[cfg(test)]
mod math_component_tests {
    use super::*;

    #[test]
    fn math_functions_inside_colour_components() {
        let cur = Color::BLACK;
        assert_eq!(Color::parse("rgb(calc(200 + 55) 0 0)", cur), Color::parse("rgb(255 0 0)", cur));
        assert_eq!(Color::parse("hsl(calc(60deg * 2) 100% 50% / calc(1 / 2))", cur), Color::parse("hsl(120 100% 50% / 0.5)", cur));
        assert_eq!(Color::parse("oklch(70% 0.15 calc(250 * 1))", cur), Color::parse("oklch(70% 0.15 250)", cur));
        assert!(Color::parse("oklch(70% 0.15 calc(250 * 1))", cur).is_some());
    }
}
