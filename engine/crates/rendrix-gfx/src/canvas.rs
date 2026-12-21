//! Per-`<canvas>` 2D raster state (A3, approved subset).
//!
//! Each `<canvas>` owns a straight-alpha RGBA buffer rasterized here on the CPU. The GPU side
//! (`Renderer::upload_canvas` / `update_canvas_region`) turns the buffer into a texture and
//! `rendrix-core/src/paint.rs` composites it as one `Item::Image`, so clips, transforms and
//! opacity apply exactly like any other image. When no `<canvas>` exists this module is never
//! touched: style/layout/paint/GPU paths are bit-identical (see the invalidation test).
//!
//! ## Approved subset
//! State: `save`/`restore` (style, transform, clip, shadow and font — **not** the path, per
//! spec), `fillStyle` / `strokeStyle` (CSS color string, linear / radial / conic gradient),
//! `lineWidth`, `lineCap` (`butt`/`round`/`square`), `lineJoin` (`miter` with limit 10 falling
//! back to `bevel`, `round`, `bevel`), `globalAlpha`, `font` (CSS font shorthand, default
//! `10px sans-serif`), `textAlign`, `textBaseline`, `shadowColor` / `shadowBlur` /
//! `shadowOffsetX` / `shadowOffsetY` (box-blur approximation; `drawImage` casts no shadow).
//! Paths: `beginPath`/`moveTo`/`lineTo`/`rect`/`arc`/`ellipse`/`closePath`, `fill` (nonzero or
//! evenodd winding) / `stroke` (centered, width scaled by `sqrt(|det CTM|)`), `fillRect` /
//! `strokeRect` / `clearRect` (all CTM-transformed; `putImageData` is not), `Path2D` objects
//! (own path, usable in `fill`/`stroke`/`clip`; string SVG constructors are unsupported),
//! `clip` (intersected with the current clip; restored on `save`/`restore`),
//! `fillText`/`strokeText`/`measureText` (shaped through the shared `TextSystem`; glyphs are
//! axis-aligned — rotation/skew of text is an approximation — and `strokeText` fills glyph
//! shapes with the stroke style).
//! Paint: `createLinearGradient` (offsets are clamped to `[0,1]` and sorted; one stop behaves as
//! a solid, two or more interpolate), `createRadialGradient` (two-circle interpolation with
//! endpoint clamping; negative radii are an error), `createConicGradient` (angle sweep with
//! wraparound interpolation),
//! `drawImage` (image or canvas source, nearest-neighbour, `globalAlpha` applies, `smoothing`
//! flags ignored), `getImageData`/`putImageData` (raw round-trip; large reads base64-encode the
//! whole rect — **perf caveat**: prefer small rects), `canvas.width/height` (setting either
//! clears the bitmap **and** resets context state, per spec), `toDataURL` (`image/png` only).
//! Miter joins use limit 10, acute spikes fall back to bevel. Anti-aliasing: none (hard 50%
//! coverage test); `globalCompositeOperation` stays `source-over`, patterns, filters, hit
//! regions, `OffscreenCanvas` and `toBlob` are **not** implemented (see report).

use crate::canvas_gpu::{self as gpu, CanvasGpu, GlyphSlot, Ink, Mix, Recorder, Tex};
use crate::canvas_region::{after, axis_rect, first, Polys, Region};
use rendrix_css::Color;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Maximum canvas edge in pixels. Larger attribute values are clamped; the clamp is observable
/// through `width`/`height` (attributes keep their value, the bitmap clamps).
pub const MAX_CANVAS_DIM: u32 = 4096;
/// Synchronous reads after which an accelerated canvas moves to the CPU: a script that keeps
/// calling `getImageData` pays for a GPU round trip each time.
const READBACKS_BEFORE_CPU: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineCap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineJoin {
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinearGradient {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// `(offset, color)`, offsets clamped to `[0,1]` and sorted ascending.
    pub stops: Vec<(f32, Color)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RadialGradient {
    pub x0: f32,
    pub y0: f32,
    pub r0: f32,
    pub x1: f32,
    pub y1: f32,
    pub r1: f32,
    /// `(offset, color)`, offsets clamped to `[0,1]` and sorted ascending.
    pub stops: Vec<(f32, Color)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConicGradient {
    pub x: f32,
    pub y: f32,
    /// Start angle in radians (clockwise from 12 o'clock, per spec).
    pub start: f32,
    /// `(offset, color)`, offsets clamped to `[0,1]` and sorted ascending.
    pub stops: Vec<(f32, Color)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Solid(Color),
    Linear(LinearGradient),
    Radial(RadialGradient),
    Conic(ConicGradient),
}

impl Paint {
    /// Highest alpha this paint reaches; zero means it can be skipped.
    pub(crate) fn alpha(&self) -> f32 {
        let stops = match self {
            Paint::Solid(c) => return c.a,
            Paint::Linear(g) => &g.stops,
            Paint::Radial(g) => &g.stops,
            Paint::Conic(g) => &g.stops,
        };
        stops.iter().map(|(_, c)| c.a).fold(0.0, f32::max)
    }
}

#[derive(Clone, Debug)]
enum PathCmd {
    Move([f32; 2]),
    Line([f32; 2]),
    Rect([f32; 4]),
    Circle {
        c: [f32; 2],
        r: f32,
        a0: f32,
        sweep: f32,
    },
    Ellipse {
        c: [f32; 2],
        r: [f32; 2],
        rot: f32,
        a0: f32,
        sweep: f32,
    },
    Quadratic([f32; 2], [f32; 2]),
    Cubic([f32; 2], [f32; 2], [f32; 2]),
    Close,
}

/// A path under construction: a context's current path or a `Path2D`.
#[derive(Clone, Debug, Default)]
pub struct Path(Vec<PathCmd>);

impl Path {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn close(&mut self) {
        self.0.push(PathCmd::Close);
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(PathCmd::Move([x, y]));
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(PathCmd::Line([x, y]));
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.0.push(PathCmd::Rect([x, y, w, h]));
    }

    pub fn quadratic_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.push(PathCmd::Quadratic([cx, cy], [x, y]));
    }

    pub fn cubic_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.push(PathCmd::Cubic([ax, ay], [bx, by], [x, y]));
    }

    /// Negative radius is an error (the JS layer maps it to `IndexSizeError`).
    pub fn arc(&mut self, x: f32, y: f32, r: f32, a0: f32, a1: f32, ccw: bool) -> Result<(), String> {
        if !r.is_finite() || r < 0.0 {
            return Err("IndexSizeError: arc radius must be non-negative".to_string());
        }
        if r > 0.0 {
            self.0.push(PathCmd::Circle { c: [x, y], r, a0, sweep: sweep_of(a0, a1, ccw) });
        }
        Ok(())
    }

    /// Spec-shaped parameter list (center, radii, rotation, angles, direction).
    #[allow(clippy::too_many_arguments)]
    pub fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, rot: f32, a0: f32, a1: f32, ccw: bool) -> Result<(), String> {
        if !rx.is_finite() || !ry.is_finite() || rx < 0.0 || ry < 0.0 {
            return Err("IndexSizeError: ellipse radii must be non-negative".to_string());
        }
        if rx > 0.0 && ry > 0.0 {
            self.0.push(PathCmd::Ellipse { c: [x, y], r: [rx, ry], rot, a0, sweep: sweep_of(a0, a1, ccw) });
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Subpath {
    pts: Vec<[f32; 2]>,
    closed: bool,
}

#[derive(Clone, Debug)]
struct Saved {
    xf: [f32; 6],
    fill: Paint,
    stroke: Paint,
    line_width: f32,
    cap: LineCap,
    join: LineJoin,
    alpha: f32,
    composite: CompositeOp,
    clip: Option<Rc<Region>>,
    shadow_color: Color,
    shadow_blur: f32,
    shadow_dx: f32,
    shadow_dy: f32,
    font: CanvasFont,
    align: CanvasTextAlign,
    baseline: CanvasTextBaseline,
}

/// Parsed CSS font shorthand for canvas text (`10px sans-serif` default). Only the fields
/// that affect shaping are kept: size in px, family list, weight and italic style. Variant
/// (`small-caps`), stretch, oblique angles and `ex`/`ch`/keyword sizes are rejected (the
/// whole declaration is then ignored, per spec).
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasFont {
    pub size: f32,
    pub families: Vec<String>,
    pub weight: u16,
    pub italic: bool,
}

impl Default for CanvasFont {
    fn default() -> CanvasFont {
        CanvasFont {
            size: 10.0,
            families: vec!["sans-serif".to_string()],
            weight: 400,
            italic: false,
        }
    }
}

/// Parse a CSS font shorthand (`[style] [weight] size[/line-height] family,...`). Returns
/// `None` when the declaration is invalid (the caller keeps the previous font).
pub fn parse_font(s: &str) -> Option<CanvasFont> {
    let toks: Vec<&str> = s.split_whitespace().collect();
    if toks.is_empty() {
        return None;
    }
    let mut idx = 0;
    let mut italic = false;
    let mut weight = 400u16;
    let mut size: Option<f32> = None;
    while idx < toks.len() {
        let t = toks[idx].to_ascii_lowercase();
        if t == "italic" || t == "oblique" || t.starts_with("oblique(") {
            italic = true;
            idx += 1;
            continue;
        }
        if t == "normal" {
            idx += 1;
            continue;
        }
        if t == "bold" {
            weight = 700;
            idx += 1;
            continue;
        }
        if t == "bolder" {
            weight = 700;
            idx += 1;
            continue;
        }
        if t == "lighter" {
            weight = 300;
            idx += 1;
            continue;
        }
        if t.ends_with("deg") && italic {
            // `oblique 10deg`: angle accepted but not rendered distinctly.
            idx += 1;
            continue;
        }
        if let Ok(n) = t.parse::<u16>() {
            if matches!(n, 100 | 200 | 300 | 400 | 500 | 600 | 700 | 800 | 900) {
                weight = n;
                idx += 1;
                continue;
            }
        }
        let base = t.split('/').next().unwrap_or("");
        if let Some(px) = parse_font_size(base) {
            size = Some(px);
            idx += 1;
            break;
        }
        return None;
    }
    let size = size.filter(|v| v.is_finite() && *v > 0.0)?;
    let fam_str = toks[idx..].join(" ");
    if fam_str.trim().is_empty() {
        return None;
    }
    let families: Vec<String> = fam_str
        .split(',')
        .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string())
        .filter(|f| !f.is_empty())
        .collect();
    if families.is_empty() {
        return None;
    }
    Some(CanvasFont {
        size,
        families,
        weight,
        italic,
    })
}

fn parse_font_size(t: &str) -> Option<f32> {
    if t.is_empty() {
        return None;
    }
    let cut = t
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '+' || c == '-' || c == 'e' || c == 'E'));
    let (num, unit) = match cut {
        Some(i) => (&t[..i], t[i..].to_ascii_lowercase()),
        None => (t, String::new()),
    };
    let n: f32 = num.parse().ok()?;
    if !n.is_finite() {
        return None;
    }
    Some(match unit.as_str() {
        "" | "px" => n,
        "pt" => n * 96.0 / 72.0,
        "pc" => n * 16.0,
        "in" => n * 96.0,
        "cm" => n * 96.0 / 2.54,
        "mm" => n * 96.0 / 25.4,
        "q" => n * 96.0 / 25.4 / 4.0,
        "em" | "rem" => n * 16.0,
        "percent" | "%" => n / 100.0 * 16.0,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasTextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
}

impl CanvasTextAlign {
    pub fn parse(s: &str) -> Option<CanvasTextAlign> {
        Some(match s {
            "start" => CanvasTextAlign::Start,
            "end" => CanvasTextAlign::End,
            "left" => CanvasTextAlign::Left,
            "right" => CanvasTextAlign::Right,
            "center" => CanvasTextAlign::Center,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasTextBaseline {
    Alphabetic,
    Top,
    Hanging,
    Middle,
    Ideographic,
    Bottom,
}

impl CanvasTextBaseline {
    pub fn parse(s: &str) -> Option<CanvasTextBaseline> {
        Some(match s {
            "alphabetic" => CanvasTextBaseline::Alphabetic,
            "top" => CanvasTextBaseline::Top,
            "hanging" => CanvasTextBaseline::Hanging,
            "middle" => CanvasTextBaseline::Middle,
            "ideographic" => CanvasTextBaseline::Ideographic,
            "bottom" => CanvasTextBaseline::Bottom,
            _ => return None,
        })
    }
}

/// One rasterized glyph for [`Canvas2D::draw_glyphs`]: device-space top-left plus
/// premultiplied RGBA (white for masks, true color for emoji). Accelerated canvases draw from
/// `slot` and need `rgba` only when [`Canvas2D::needs_glyph_pixels`] says so.
#[derive(Clone, Debug, Default)]
pub struct PlacedGlyph {
    pub dx: i32,
    pub dy: i32,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    pub is_color: bool,
    pub slot: Option<GlyphSlot>,
}

/// 2D context of one `<canvas>`. All coordinates in user space until `fill`/`stroke` time, when
/// the CTM is applied. Pixels live in `pixels` (straight-alpha RGBA, row-major) or, for an
/// accelerated canvas, in the recorder's texture; never in both.
pub struct Canvas2D {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    xf: [f32; 6],
    stack: Vec<Saved>,
    fill: Paint,
    stroke: Paint,
    line_width: f32,
    cap: LineCap,
    join: LineJoin,
    alpha: f32,
    composite: CompositeOp,
    path: Path,
    /// Everything visible after all `clip()` calls so far.
    clip: Option<Rc<Region>>,
    shadow_color: Color,
    shadow_blur: f32,
    shadow_dx: f32,
    shadow_dy: f32,
    font: CanvasFont,
    align: CanvasTextAlign,
    baseline: CanvasTextBaseline,
    dirty: Option<[u32; 4]>,
    gpu: Option<Box<Recorder>>,
    /// The store's GPU state, for canvases that become large enough on resize.
    share: Option<Share>,
    cpu_only: bool,
    /// Texture-cache key of these pixels while another canvas may still draw from them.
    snapshot: Option<u64>,
    /// Canvases with unflushed draws that sample this one's texture.
    readers: Vec<u32>,
}

impl Canvas2D {
    pub fn new(width: u32, height: u32) -> Canvas2D {
        let (w, h) = (width.min(MAX_CANVAS_DIM), height.min(MAX_CANVAS_DIM));
        Canvas2D {
            width: w,
            height: h,
            pixels: vec![0u8; (w * h * 4) as usize],
            xf: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            stack: Vec::new(),
            fill: Paint::Solid(Color::rgba(0.0, 0.0, 0.0, 1.0)),
            stroke: Paint::Solid(Color::rgba(0.0, 0.0, 0.0, 1.0)),
            line_width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            alpha: 1.0,
            composite: CompositeOp::SourceOver,
            path: Path::default(),
            clip: None,
            shadow_color: Color::TRANSPARENT,
            shadow_blur: 0.0,
            shadow_dx: 0.0,
            shadow_dy: 0.0,
            font: CanvasFont::default(),
            align: CanvasTextAlign::Start,
            baseline: CanvasTextBaseline::Alphabetic,
            dirty: None,
            gpu: None,
            share: None,
            cpu_only: false,
            snapshot: None,
            readers: Vec::new(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Resize clears the bitmap and resets all context state (matches the spec for setting
    /// `canvas.width`/`height`).
    pub fn resize(&mut self, width: u32, height: u32) {
        let mut next = Canvas2D::new(width, height);
        self.drop_snapshot();
        (next.share, next.cpu_only) = (self.share.take(), self.cpu_only);
        next.enter_gpu(true);
        if self.width > 0 && self.height > 0 {
            next.mark_full();
        }
        *self = next;
    }

    fn drop_snapshot(&mut self) {
        if let (Some(key), Some(share)) = (self.snapshot.take(), &self.share) {
            share.borrow_mut().drop_image(key);
        }
    }

    /// Note changed pixels (`x0, y0, x1, y1`; clamped to the canvas).
    fn mark(&mut self, b: [i32; 4]) {
        let b = clamp_box(b, self.limit());
        if b[0] >= b[2] || b[1] >= b[3] {
            return;
        }
        self.drop_snapshot();
        let r @ [x, y, w, h] = [b[0], b[1], b[2] - b[0], b[3] - b[1]].map(|v| v as u32);
        self.dirty = Some(match self.dirty {
            None => r,
            Some(d) => {
                let x0 = d[0].min(x);
                let y0 = d[1].min(y);
                let x1 = (d[0] + d[2]).max(x + w);
                let y1 = (d[1] + d[3]).max(y + h);
                [x0, y0, x1 - x0, y1 - y0]
            }
        });
    }

    pub fn take_dirty(&mut self) -> Option<[u32; 4]> {
        self.dirty.take()
    }

    /// Mark the whole bitmap dirty (used when an attribute resize changes the size outside any
    /// draw op, so the next upload refreshes the recreated GPU target).
    pub fn mark_full(&mut self) {
        if self.width > 0 && self.height > 0 {
            self.dirty = Some([0, 0, self.width, self.height]);
        }
    }

    // ---- state ---------------------------------------------------------------------------

    pub fn save(&mut self) {
        self.stack.push(Saved {
            xf: self.xf,
            fill: self.fill.clone(),
            stroke: self.stroke.clone(),
            line_width: self.line_width,
            cap: self.cap,
            join: self.join,
            alpha: self.alpha,
            composite: self.composite,
            clip: self.clip.clone(),
            shadow_color: self.shadow_color,
            shadow_blur: self.shadow_blur,
            shadow_dx: self.shadow_dx,
            shadow_dy: self.shadow_dy,
            font: self.font.clone(),
            align: self.align,
            baseline: self.baseline,
        });
    }

    pub fn restore(&mut self) {
        if let Some(s) = self.stack.pop() {
            self.xf = s.xf;
            self.fill = s.fill;
            self.stroke = s.stroke;
            self.line_width = s.line_width;
            self.cap = s.cap;
            self.join = s.join;
            self.alpha = s.alpha;
            self.composite = s.composite;
            self.clip = s.clip;
            self.shadow_color = s.shadow_color;
            self.shadow_blur = s.shadow_blur;
            self.shadow_dx = s.shadow_dx;
            self.shadow_dy = s.shadow_dy;
            self.font = s.font;
            self.align = s.align;
            self.baseline = s.baseline;
        }
    }

    /// `setTransform`: non-finite values are ignored (per spec).
    pub fn set_transform(&mut self, m: [f32; 6]) {
        if m.iter().all(|v| v.is_finite()) {
            self.xf = m;
        }
    }

    /// `translate`/`scale`/`rotate` post-multiply: non-finite values are ignored (per spec).
    pub fn transform(&mut self, m: [f32; 6]) {
        if m.iter().all(|v| v.is_finite()) {
            self.xf = mul_affine(self.xf, m);
        }
    }

    pub fn set_fill(&mut self, p: Paint) {
        self.fill = p;
    }

    pub fn set_stroke(&mut self, p: Paint) {
        self.stroke = p;
    }

    /// Non-finite or non-positive widths are ignored (per spec).
    pub fn set_line_width(&mut self, w: f32) {
        if w.is_finite() && w > 0.0 {
            self.line_width = w;
        }
    }

    pub fn set_line_cap(&mut self, c: LineCap) {
        self.cap = c;
    }

    pub fn set_line_join(&mut self, j: LineJoin) {
        self.join = j;
    }

    /// Values outside `[0,1]` (or non-finite) are ignored (per spec).
    pub fn set_alpha(&mut self, a: f32) {
        if a.is_finite() && (0.0..=1.0).contains(&a) {
            self.alpha = a;
        }
    }

    pub fn set_composite(&mut self, op: CompositeOp) {
        self.composite = op;
    }

    pub fn composite(&self) -> CompositeOp {
        self.composite
    }

    pub fn set_shadow_color(&mut self, c: Color) {
        self.shadow_color = c;
    }

    /// Negative or non-finite blurs are ignored (per spec).
    pub fn set_shadow_blur(&mut self, b: f32) {
        if b.is_finite() && b >= 0.0 {
            self.shadow_blur = b;
        }
    }

    /// Non-finite offsets are ignored (per spec).
    pub fn set_shadow_offset(&mut self, dx: f32, dy: f32) {
        if dx.is_finite() && dy.is_finite() {
            self.shadow_dx = dx;
            self.shadow_dy = dy;
        }
    }

    /// Invalid declarations are ignored, keeping the previous font (per spec).
    pub fn set_font(&mut self, font: &str) -> Result<(), String> {
        match parse_font(font) {
            Some(f) => {
                self.font = f;
                Ok(())
            }
            None => Err(format!("SyntaxError: invalid font '{font}'")),
        }
    }

    /// Invalid keywords are ignored (per spec).
    pub fn set_text_align(&mut self, a: &str) {
        if let Some(v) = CanvasTextAlign::parse(a) {
            self.align = v;
        }
    }

    /// Invalid keywords are ignored (per spec).
    pub fn set_text_baseline(&mut self, b: &str) {
        if let Some(v) = CanvasTextBaseline::parse(b) {
            self.baseline = v;
        }
    }

    /// Snapshot of the text state for shaping (the caller shapes through `TextSystem`).
    pub fn font(&self) -> CanvasFont {
        self.font.clone()
    }

    pub fn text_align(&self) -> CanvasTextAlign {
        self.align
    }

    pub fn text_baseline(&self) -> CanvasTextBaseline {
        self.baseline
    }

    pub fn ctm(&self) -> [f32; 6] {
        self.xf
    }

    pub fn apply_ctm(&self, p: [f32; 2]) -> [f32; 2] {
        apply_affine(self.xf, p)
    }

    pub fn fill_paint(&self) -> Paint {
        self.fill.clone()
    }

    pub fn stroke_paint(&self) -> Paint {
        self.stroke.clone()
    }

    pub fn global_alpha(&self) -> f32 {
        self.alpha
    }

    fn shadow_active(&self) -> bool {
        self.shadow_color.a > 0.0 && (self.shadow_blur > 0.0 || self.shadow_dx != 0.0 || self.shadow_dy != 0.0)
    }

    /// Box-blur radius in device pixels (shadow offsets apply in device space).
    fn shadow_radius(&self) -> i32 {
        ((self.shadow_blur / 2.0).ceil().max(0.0) as u32).min(256) as i32
    }

    /// Shadow colour and whole-pixel offset.
    fn shadow_ink(&self) -> ([f32; 4], [i32; 2]) {
        let c = self.shadow_color;
        ([c.r, c.g, c.b, c.a], [self.shadow_dx.round() as i32, self.shadow_dy.round() as i32])
    }

    // ---- paths ---------------------------------------------------------------------------

    /// The current path, for building it.
    pub fn path_mut(&mut self) -> &mut Path {
        &mut self.path
    }

    pub fn begin_path(&mut self) {
        self.path.clear();
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to(x, y);
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to(x, y);
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.path.rect(x, y, w, h);
    }

    pub fn arc(&mut self, x: f32, y: f32, r: f32, a0: f32, a1: f32, ccw: bool) -> Result<(), String> {
        self.path.arc(x, y, r, a0, a1, ccw)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ellipse(&mut self, x: f32, y: f32, rx: f32, ry: f32, rot: f32, a0: f32, a1: f32, ccw: bool) -> Result<(), String> {
        self.path.ellipse(x, y, rx, ry, rot, a0, a1, ccw)
    }

    pub fn close_path(&mut self) {
        self.path.close();
    }

    // ---- paint ---------------------------------------------------------------------------

    pub fn fill(&mut self) {
        self.fill_rule(false);
    }

    /// Fill the current path with the nonzero or even-odd rule.
    pub fn fill_rule(&mut self, evenodd: bool) {
        let path = std::mem::take(&mut self.path);
        self.fill_impl(&path.0, evenodd);
        self.path = path;
    }

    /// `fill(path)` / `fill(path, fillRule)`: unknown `Path2D` ids are an error.
    pub fn fill_with(&mut self, paths: &PathStore, id: u64, evenodd: bool) -> Result<(), String> {
        match paths.paths.get(&id) {
            Some(p) => {
                self.fill_impl(&p.0, evenodd);
                Ok(())
            }
            None => Err("InvalidStateError: unknown Path2D".to_string()),
        }
    }

    pub fn stroke(&mut self) {
        let path = std::mem::take(&mut self.path);
        self.stroke_impl(&path.0);
        self.path = path;
    }

    /// `stroke(path)`: unknown `Path2D` ids are an error.
    pub fn stroke_with(&mut self, paths: &PathStore, id: u64) -> Result<(), String> {
        match paths.paths.get(&id) {
            Some(p) => {
                self.stroke_impl(&p.0);
                Ok(())
            }
            None => Err("InvalidStateError: unknown Path2D".to_string()),
        }
    }

    /// Intersect the current path with the clip stack (empty paths clip everything away).
    pub fn clip(&mut self) {
        self.clip_rule(false);
    }

    pub fn clip_rule(&mut self, evenodd: bool) {
        let path = std::mem::take(&mut self.path);
        self.clip_impl(&path.0, evenodd);
        self.path = path;
    }

    /// `clip(path)` / `clip(path, fillRule)`: unknown `Path2D` ids are an error.
    pub fn clip_with(&mut self, paths: &PathStore, id: u64, evenodd: bool) -> Result<(), String> {
        match paths.paths.get(&id) {
            Some(p) => {
                self.clip_impl(&p.0, evenodd);
                Ok(())
            }
            None => Err("InvalidStateError: unknown Path2D".to_string()),
        }
    }

    fn clip_impl(&mut self, cmds: &[PathCmd], evenodd: bool) {
        let mut r = Region::fill(&self.polys(cmds), evenodd, self.limit());
        if let Some(c) = &self.clip {
            r = r.intersect(c);
        }
        self.clip = Some(Rc::new(r));
    }

    pub fn fill_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.fill_corners([x, y, w, h], false);
    }

    /// `clearRect` is CTM-transformed (unlike `putImageData`); cleared pixels become transparent.
    pub fn clear_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.fill_corners([x, y, w, h], true);
    }

    fn fill_corners(&mut self, r: [f32; 4], clear: bool) {
        let Some(inv) = self.inverse() else { return };
        let paint = if clear { Paint::Solid(Color::TRANSPARENT) } else { self.fill.clone() };
        if !clear && paint.alpha() * self.alpha <= 0.0 {
            return;
        }
        let q = self.corners(r);
        // A rotated or skewed rectangle is one quad for the GPU; no spans needed.
        if self.gpu.is_some() && !self.shadow_active() && axis_rect(&q).is_none() && q.iter().flatten().all(|v| v.is_finite()) {
            let alpha = if clear { 1.0 } else { self.alpha };
            let quad = [q[0], sub(q[1], q[0]), sub(q[3], q[0])];
            let (mix, g) = self.recorder(clear);
            g.fill_quad(gpu::FILL, quad, [0.0; 2], &Ink { paint: &paint, alpha, inv, shadow: None }, &mix);
            return self.mark(self.limit());
        }
        let shape = Region::fill(&vec![(q.to_vec(), true)], false, self.limit());
        self.paint_region(&shape, &paint, inv, clear);
    }

    pub fn stroke_rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        let Some(inv) = self.inverse() else { return };
        let paint = self.stroke.clone();
        if paint.alpha() * self.alpha <= 0.0 {
            return;
        }
        let q = self.corners([x, y, w, h]);
        if let Some(b) = axis_rect(&q).filter(|b| self.join == LineJoin::Miter && !self.shadow_active() && b[0] < b[2] && b[1] < b[3]) {
            // Four disjoint pixel rectangles around the hole.
            for r in ring_rects(b, self.half_width(), self.limit()) {
                self.paint_region(&Region::rect(r), &paint, inv, false);
            }
            return;
        }
        let shape = Region::stroke(&vec![(q.to_vec(), true)], self.half_width(), self.cap, self.join, self.limit());
        self.paint_region(&shape, &paint, inv, false);
    }

    /// `drawImage` subset: blit `src` (straight-alpha, `sw`×`sh`) from the rect `from`
    /// (x, y, w, h in source pixels) into the user-space rect `to`, inverse-mapped through the
    /// CTM so translate/scale/rotate all apply. Nearest-neighbour; `globalAlpha` applies.
    /// `key` names the image for the GPU texture cache.
    pub fn draw_image(&mut self, src: &[u8], (sw, sh): (u32, u32), key: Option<u64>, from: [f32; 4], to: [f32; 4]) {
        if from[2] == 0.0 || from[3] == 0.0 || to[2] == 0.0 || to[3] == 0.0 || src.len() < sw as usize * sh as usize * 4 {
            return;
        }
        let Some(inv) = self.inverse() else { return };
        if let Some(shared) = self.gpu() {
            let tex = {
                let mut g = shared.borrow_mut();
                match key {
                    Some(k) => g.image(k, sw, sh, src),
                    None => g.upload(sw, sh, src),
                }
            };
            if let Some(tex) = tex {
                self.draw_tex(&tex, false, from, to);
            }
            return;
        }
        let Some(b) = self.pixel_box(&self.corners(to)) else { return };
        let clip = self.clip.clone();
        for y in b[1]..b[3] {
            for x in b[0]..b[2] {
                if clip.as_ref().is_some_and(|c| !c.contains(x, y)) {
                    continue;
                }
                let u = apply_affine(inv, [x as f32 + 0.5, y as f32 + 0.5]);
                let (tx, ty) = ((u[0] - to[0]) / to[2], (u[1] - to[1]) / to[3]);
                let (fx, fy) = (from[0] + tx * from[2], from[1] + ty * from[3]);
                if !(0.0..1.0).contains(&tx) || !(0.0..1.0).contains(&ty) || fx < 0.0 || fy < 0.0 || fx >= sw as f32 || fy >= sh as f32 {
                    continue;
                }
                let s = &src[((fy as u32) * sw + (fx as u32)) as usize * 4..][..4];
                let a = s[3] as f32 / 255.0 * self.alpha;
                if a <= 0.0 {
                    continue;
                }
                let di = (y as u32 * self.width + x as u32) as usize * 4;
                blend(&mut self.pixels[di..di + 4], self.composite, s[0] as f32 / 255.0, s[1] as f32 / 255.0, s[2] as f32 / 255.0, a);
            }
        }
        self.mark(b);
    }

    /// GPU half of `drawImage`; `premul` for canvas textures.
    fn draw_tex(&mut self, tex: &Tex, premul: bool, mut from: [f32; 4], to: [f32; 4]) {
        if self.inverse().is_none() || from[2] == 0.0 || from[3] == 0.0 || to[2] == 0.0 || to[3] == 0.0 {
            return;
        }
        let q = self.corners(to);
        let Some(b) = self.pixel_box(&q) else { return };
        let (u, v) = (sub(q[1], q[0]), sub(q[3], q[0]));
        let mut quad = [q[0], u, v];
        if u[1] == 0.0 && v[0] == 0.0 {
            // Axis-aligned: snap the quad to the pixels it covers and shift the source to match, so
            // coverage never depends on how the hardware rounds an edge.
            for (k, len) in [(0, u[0]), (1, v[1])] {
                let (lo, hi) = (q[0][k].min(q[0][k] + len), q[0][k].max(q[0][k] + len));
                let (a, z) = (first(lo) as f32, first(hi) as f32);
                if a >= z {
                    return;
                }
                let per = from[k + 2] / len;
                from[k] += (a - q[0][k]) * per;
                from[k + 2] = (z - a) * per;
                quad[0][k] = a;
                quad[1 + k][k] = z - a;
            }
        }
        let tint = [1.0, 1.0, 1.0, self.alpha];
        let (mix, g) = self.recorder(false);
        g.image(tex, premul, from, quad, tint, &mix);
        self.mark(b);
    }

    /// Blit pre-rasterized glyphs (shaped by the caller through `TextSystem`). `dx`/`dy`
    /// are device-space top-left corners, `rgba` is premultiplied (white masks, true color
    /// for emoji). Mask glyphs are tinted with `paint` (sampled per pixel, so gradients
    /// apply); color glyphs keep their own colors. Clip, shadow and `globalAlpha` apply.
    pub fn draw_glyphs(&mut self, glyphs: &[PlacedGlyph], paint: &Paint, alpha: f32) {
        if glyphs.is_empty() || paint.alpha() * alpha <= 0.0 {
            return;
        }
        let Some(inv) = self.inverse() else { return };
        let limit = self.limit();
        let mut b = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        for g in glyphs {
            b = [b[0].min(g.dx), b[1].min(g.dy), b[2].max(g.dx + g.w as i32), b[3].max(g.dy + g.h as i32)];
        }
        let r = self.shadow_radius();
        if self.shadow_active() && self.needs_glyph_pixels() {
            let within = clamp_box(grow(b, r + 1), limit);
            if within[0] < within[2] && within[1] < within[3] {
                let w = within[2] - within[0];
                let mut cov = vec![0.0f32; (w * (within[3] - within[1])) as usize];
                for g in glyphs.iter().filter(|g| !g.rgba.is_empty()) {
                    for row in 0..g.h as i32 {
                        for col in 0..g.w as i32 {
                            let (x, y) = (g.dx + col, g.dy + row);
                            if x < within[0] || y < within[1] || x >= within[2] || y >= within[3] {
                                continue;
                            }
                            let a = g.rgba[(row * g.w as i32 + col) as usize * 4 + 3] as f32 / 255.0;
                            let c = &mut cov[((y - within[1]) * w + x - within[0]) as usize];
                            *c = c.max(a);
                        }
                    }
                }
                self.paint_shadow(&cov, within, paint, alpha, inv);
            }
        }
        if self.gpu.is_some() {
            let hard = (self.shadow_active() && r == 0).then(|| self.shadow_ink());
            let (mix, rec) = self.recorder(false);
            for shadow in hard.map(Some).into_iter().chain([None]) {
                let ink = Ink { paint, alpha, inv, shadow };
                for g in glyphs {
                    if let Some(slot) = &g.slot {
                        rec.glyph(slot, g.dx, g.dy, &ink, &mix);
                    }
                }
            }
            return self.mark(limit);
        }
        for g in glyphs {
            for row in 0..g.h as i32 {
                for col in 0..g.w as i32 {
                    let si = (row * g.w as i32 + col) as usize * 4;
                    let a = g.rgba[si + 3] as f32 / 255.0;
                    let (x, y) = (g.dx + col, g.dy + row);
                    if a * alpha <= 0.0 || x < 0 || y < 0 || x >= limit[2] || y >= limit[3] || self.clip.as_ref().is_some_and(|c| !c.contains(x, y)) {
                        continue;
                    }
                    let c = if g.is_color {
                        let straight = |k: usize| g.rgba[si + k] as f32 / 255.0 / a;
                        [straight(0), straight(1), straight(2), 1.0]
                    } else {
                        sample(paint, inv, x as f32 + 0.5, y as f32 + 0.5)
                    };
                    let di = (y as u32 * self.width + x as u32) as usize * 4;
                    blend(&mut self.pixels[di..di + 4], self.composite, c[0], c[1], c[2], c[3] * a * alpha);
                }
            }
        }
        self.mark(b);
    }

    /// Composite a blurred, offset, shadow-colored copy of a coverage mask (`cov` over the
    /// device-space box `within`). Coverage is geometric (0..1); the shape's own alpha comes
    /// from sampling `paint`. The shadow is clipped like any other drawing.
    fn paint_shadow(&mut self, cov: &[f32], within: [i32; 4], paint: &Paint, alpha: f32, inv: [f32; 6]) {
        let (w, h) = ((within[2] - within[0]) as u32, (within[3] - within[1]) as u32);
        let blurred = box_blur(cov, w, h, self.shadow_radius() as u32);
        let (s, d) = self.shadow_ink();
        let b = [within[0] + d[0], within[1] + d[1], within[2] + d[0], within[3] + d[1]];
        let at = |col: u32, row: u32| {
            let c = blurred[(row * w + col) as usize];
            if c <= 0.0 { 0.0 } else { c * sample(paint, inv, within[0] as f32 + col as f32 + 0.5, within[1] as f32 + row as f32 + 0.5)[3] }
        };
        if self.gpu.is_some() {
            let mut px = vec![255u8; (w * h * 4) as usize];
            for (i, p) in px.chunks_exact_mut(4).enumerate() {
                p[3] = (at(i as u32 % w, i as u32 / w) * 255.0).round() as u8;
            }
            let (mix, g) = self.recorder(false);
            let tex = g.shared().borrow_mut().upload(w, h, &px);
            if let Some(tex) = tex {
                let quad = [[b[0] as f32, b[1] as f32], [w as f32, 0.0], [0.0, h as f32]];
                g.image(&tex, false, [0.0, 0.0, w as f32, h as f32], quad, [s[0], s[1], s[2], s[3] * alpha], &mix);
            }
            return self.mark(b);
        }
        for row in 0..h {
            for col in 0..w {
                let (x, y) = (b[0] + col as i32, b[1] + row as i32);
                if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || self.clip.as_ref().is_some_and(|c| !c.contains(x, y)) {
                    continue;
                }
                let a = at(col, row) * s[3] * alpha;
                if a > 0.0 {
                    let di = (y as u32 * self.width + x as u32) as usize * 4;
                    blend(&mut self.pixels[di..di + 4], self.composite, s[0], s[1], s[2], a);
                }
            }
        }
        self.mark(b);
    }

    /// Read a straight-alpha rect; out-of-canvas pixels are transparent (per spec). On the GPU
    /// this waits for the canvas's pending work.
    pub fn get_data(&mut self, x: i32, y: i32, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; w as usize * h as usize * 4];
        let b = clamp_box([x, y, x.saturating_add_unsigned(w), y.saturating_add_unsigned(h)], self.limit());
        if b[0] >= b[2] || b[1] >= b[3] {
            return out;
        }
        let n = (b[2] - b[0]) as usize * 4;
        let read = self.gpu.as_mut().map(|g| g.read([b[0] as u32, b[1] as u32], [(b[2] - b[0]) as u32, (b[3] - b[1]) as u32]));
        for row in b[1]..b[3] {
            let di = ((row - y) as usize * w as usize + (b[0] - x) as usize) * 4;
            let src = match &read {
                Some(p) => &p[(row - b[1]) as usize * n..][..n],
                None => &self.pixels[(row as usize * self.width as usize + b[0] as usize) * 4..][..n],
            };
            out[di..di + n].copy_from_slice(src);
        }
        self.settle_backend();
        out
    }

    /// Raw copy (ignores CTM and `globalAlpha`, per spec).
    pub fn put_data(&mut self, data: &[u8], w: u32, h: u32, dx: i32, dy: i32) {
        let b = clamp_box([dx, dy, dx.saturating_add_unsigned(w), dy.saturating_add_unsigned(h)], self.limit());
        if b[0] >= b[2] || b[1] >= b[3] || data.len() < w as usize * h as usize * 4 {
            return;
        }
        let from = [(b[0] - dx) as u32, (b[1] - dy) as u32];
        if let Some(g) = &mut self.gpu {
            g.put(data, w, from, [b[0] as u32, b[1] as u32], [(b[2] - b[0]) as u32, (b[3] - b[1]) as u32]);
        } else {
            let n = (b[2] - b[0]) as usize * 4;
            for row in 0..(b[3] - b[1]) as usize {
                let si = ((from[1] as usize + row) * w as usize + from[0] as usize) * 4;
                let di = ((b[1] as usize + row) * self.width as usize + b[0] as usize) * 4;
                self.pixels[di..di + n].copy_from_slice(&data[si..si + n]);
            }
        }
        self.mark(b);
    }

    /// PNG bytes for `toDataURL` (`None` when the bitmap is empty).
    pub fn to_png_bytes(&mut self) -> Option<Vec<u8>> {
        use image::ImageEncoder;
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let (w, h) = self.size();
        let mut buf = Vec::new();
        let enc = image::codecs::png::PngEncoder::new(&mut buf);
        enc.write_image(&self.read_pixels(), w, h, image::ExtendedColorType::Rgba8).ok()?;
        self.settle_backend();
        Some(buf)
    }

    /// Every pixel, straight alpha.
    pub fn read_pixels(&mut self) -> std::borrow::Cow<'_, [u8]> {
        match &mut self.gpu {
            Some(g) => g.read([0, 0], [self.width, self.height]).into(),
            None => self.pixels.as_slice().into(),
        }
    }

    // ---- backend ---------------------------------------------------------------------------

    /// `"gpu"` or `"cpu"`.
    pub fn backend(&self) -> &'static str {
        if self.gpu.is_some() { "gpu" } else { "cpu" }
    }

    /// Shared GPU state of an accelerated canvas, for placing glyphs in its atlas.
    pub fn gpu(&self) -> Option<Rc<RefCell<CanvasGpu>>> {
        self.gpu.as_ref().map(|g| g.shared())
    }

    /// Texture holding an accelerated canvas, up to date with everything drawn so far once the
    /// store's encoder is submitted.
    pub fn flushed_texture(&mut self) -> Option<wgpu::Texture> {
        let g = self.gpu.as_mut()?;
        g.flush();
        Some(g.texture().clone())
    }

    /// True when glyph coverage is needed on the CPU (blurred text shadows).
    pub fn needs_glyph_pixels(&self) -> bool {
        self.gpu.is_none() || (self.shadow_active() && self.shadow_radius() > 0)
    }

    /// `willReadFrequently`: stay on the CPU for good.
    pub fn prefer_cpu(&mut self) {
        self.cpu_only = true;
        self.leave_gpu();
    }

    /// A canvas that keeps being read back is cheaper on the CPU.
    fn settle_backend(&mut self) {
        if self.gpu.as_ref().is_some_and(|g| g.readbacks >= READBACKS_BEFORE_CPU) {
            self.prefer_cpu();
        }
    }

    fn leave_gpu(&mut self) {
        if self.gpu.is_some() {
            self.pixels = self.read_pixels().into_owned();
            self.gpu = None;
            self.mark_full();
        }
    }

    /// Move to the GPU when the store has one and the canvas is large enough to gain from it.
    fn enter_gpu(&mut self, blank: bool) {
        let Some(share) = self.share.as_ref().filter(|_| !self.cpu_only && self.gpu.is_none()) else { return };
        if self.width == 0 || self.height == 0 || self.width * self.height < share.borrow().min_area {
            return;
        }
        let mut g = Box::new(Recorder::new(share.clone(), self.width, self.height));
        if !blank {
            g.put(&self.pixels, self.width, [0, 0], [0, 0], [self.width, self.height]);
        }
        self.pixels = Vec::new();
        self.gpu = Some(g);
        if !blank {
            self.mark_full();
        }
    }

    fn recorder(&mut self, clear: bool) -> (Mix<'_>, &mut Recorder) {
        (Mix { op: self.composite, clear, clip: self.clip.as_ref() }, self.gpu.as_mut().expect("accelerated canvas"))
    }

    // ---- internals -------------------------------------------------------------------------

    /// Device-to-user matrix; `None` when nothing can be painted.
    fn inverse(&self) -> Option<[f32; 6]> {
        invert_affine(self.xf).filter(|_| self.width > 0 && self.height > 0)
    }

    fn limit(&self) -> [i32; 4] {
        [0, 0, self.width as i32, self.height as i32]
    }

    /// Device-space corners of a user-space `x, y, w, h` rectangle.
    fn corners(&self, [x, y, w, h]: [f32; 4]) -> [[f32; 2]; 4] {
        [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|p| apply_affine(self.xf, p))
    }

    /// Pixel box around `p`, inside the canvas.
    fn pixel_box(&self, p: &[[f32; 2]]) -> Option<[i32; 4]> {
        let lo = |k: usize| p.iter().map(|q| q[k]).fold(f32::MAX, f32::min).floor() as i32;
        let hi = |k: usize| p.iter().map(|q| q[k]).fold(f32::MIN, f32::max).ceil() as i32;
        let b = clamp_box([lo(0), lo(1), hi(0), hi(1)], self.limit());
        (b[0] < b[2] && b[1] < b[3]).then_some(b)
    }

    fn polys(&self, cmds: &[PathCmd]) -> Polys {
        flatten(cmds).into_iter().map(|s| (s.pts.iter().map(|p| apply_affine(self.xf, *p)).collect(), s.closed)).collect()
    }

    /// Half the stroke width in device pixels.
    fn half_width(&self) -> f32 {
        let det = (self.xf[0] * self.xf[3] - self.xf[1] * self.xf[2]).abs();
        (self.line_width * det.sqrt()).max(0.5) / 2.0
    }

    fn fill_impl(&mut self, cmds: &[PathCmd], evenodd: bool) {
        let Some(inv) = self.inverse() else { return };
        let paint = self.fill.clone();
        if paint.alpha() * self.alpha <= 0.0 {
            return;
        }
        if !self.shadow_active() {
            if let Some([c, u, v]) = whole_ellipse(cmds, self.xf) {
                return self.paint_ellipse(c, u, v, 0.0, &paint, inv);
            }
        }
        let shape = Region::fill(&self.polys(cmds), evenodd, self.limit());
        self.paint_region(&shape, &paint, inv, false);
    }

    fn stroke_impl(&mut self, cmds: &[PathCmd]) {
        let Some(inv) = self.inverse() else { return };
        let paint = self.stroke.clone();
        if paint.alpha() * self.alpha <= 0.0 {
            return;
        }
        let half = self.half_width();
        let quads = self.gpu.is_some() && !self.shadow_active();
        if !self.shadow_active() {
            if let Some([c, u, v]) = whole_ellipse(cmds, self.xf) {
                // Under a similarity a stroked circle is a ring.
                let (r, r2) = (u[0].hypot(u[1]), v[0].hypot(v[1]));
                if (r - r2).abs() <= r * 1e-4 && (u[0] * v[0] + u[1] * v[1]).abs() <= r * r * 1e-4 && r > 0.0 {
                    let k = (r + half) / r;
                    let inner = ((r - half) / (r + half)).max(0.0);
                    return self.paint_ellipse(c, u.map(|x| x * k), v.map(|x| x * k), inner * inner, &paint, inv);
                }
            }
        }
        let polys = self.polys(cmds);
        if let ([(p, false)], true) = (polys.as_slice(), quads) {
            if let Ok([a, b]) = <[[f32; 2]; 2]>::try_from(p.as_slice()) {
                let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                if len > 1e-3 && len.is_finite() {
                    // One segment: a capsule quad.
                    let d = [(b[0] - a[0]) / len, (b[1] - a[1]) / len];
                    let reach = if self.cap == LineCap::Square { half } else { 0.0 };
                    let (n, back) = ([-d[1] * half, d[0] * half], reach + half);
                    let o = [a[0] - d[0] * back - n[0], a[1] - d[1] * back - n[1]];
                    let full = len + 2.0 * back;
                    let quad = [o, [d[0] * full, d[1] * full], [n[0] * 2.0, n[1] * 2.0]];
                    let alpha = self.alpha;
                    let (mix, g) = self.recorder(false);
                    g.fill_quad(gpu::CAPSULE, quad, [len + 2.0 * reach, half], &Ink { paint: &paint, alpha, inv, shadow: None }, &mix);
                    return self.mark(self.limit());
                }
            }
        }
        let shape = Region::stroke(&polys, half, self.cap, self.join, self.limit());
        self.paint_region(&shape, &paint, inv, false);
    }

    /// Ellipse with centre `c` and half axes `u`, `v`; `inner` is the squared relative radius of
    /// the hole.
    fn paint_ellipse(&mut self, c: [f32; 2], u: [f32; 2], v: [f32; 2], inner: f32, paint: &Paint, inv: [f32; 6]) {
        if self.gpu.is_none() {
            let shape = Region::ellipse(c, u, v, inner, self.limit());
            return self.paint_region(&shape, paint, inv, false);
        }
        let quad = [[c[0] - u[0] - v[0], c[1] - u[1] - v[1]], [u[0] * 2.0, u[1] * 2.0], [v[0] * 2.0, v[1] * 2.0]];
        let alpha = self.alpha;
        let (mix, g) = self.recorder(false);
        g.fill_quad(gpu::ELLIPSE, quad, [inner, 0.0], &Ink { paint, alpha, inv, shadow: None }, &mix);
        self.mark(self.limit());
    }

    /// Paint a pixel region (and its shadow) with the current clip, alpha and composite mode.
    fn paint_region(&mut self, shape: &Region, paint: &Paint, inv: [f32; 6], clear: bool) {
        if shape.is_empty() {
            return;
        }
        let alpha = if clear { 1.0 } else { self.alpha };
        let b = shape.bounds;
        if !clear && self.shadow_active() {
            let r = self.shadow_radius();
            let within = clamp_box(grow(b, r + 1), self.limit());
            if self.gpu.is_some() {
                let ink = Ink { paint, alpha, inv, shadow: Some(self.shadow_ink()) };
                let (mix, g) = self.recorder(false);
                if r == 0 {
                    g.fill_region(shape, &ink, &mix);
                } else {
                    g.shadow_region(shape, r, within, &ink, &mix);
                }
            } else {
                let w = (within[2] - within[0]) as usize;
                let mut cov = vec![0.0f32; w * (within[3] - within[1]) as usize];
                for y in b[1]..b[3] {
                    let row = (y - within[1]) as usize * w;
                    for s in shape.row(y) {
                        cov[row + (s[0] - within[0]) as usize..row + (s[1] - within[0]) as usize].fill(1.0);
                    }
                }
                self.paint_shadow(&cov, within, paint, alpha, inv);
            }
        }
        if self.gpu.is_some() {
            let (mix, g) = self.recorder(clear);
            g.fill_region(shape, &Ink { paint, alpha, inv, shadow: None }, &mix);
            return self.mark(self.limit());
        }
        let clipped = self.clip.as_ref().map(|c| shape.intersect(c));
        let shape = clipped.as_ref().unwrap_or(shape);
        let flat = match paint {
            _ if clear => Some([0; 4]),
            Paint::Solid(c) if c.a * alpha >= 1.0 && matches!(self.composite, CompositeOp::SourceOver | CompositeOp::Copy) => {
                Some([c.r, c.g, c.b, 1.0].map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8))
            }
            _ => None,
        };
        for y in shape.bounds[1]..shape.bounds[3] {
            for s in shape.row(y) {
                let at = |x: i32| (y as u32 * self.width + x as u32) as usize * 4;
                let line = &mut self.pixels[at(s[0])..at(s[1])];
                if let Some(px) = flat {
                    line.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&px));
                    continue;
                }
                for (i, p) in line.chunks_exact_mut(4).enumerate() {
                    let c = sample(paint, inv, (s[0] + i as i32) as f32 + 0.5, y as f32 + 0.5);
                    blend(p, self.composite, c[0], c[1], c[2], c[3] * alpha);
                }
            }
        }
        self.mark(shape.bounds);
    }
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn grow(b: [i32; 4], by: i32) -> [i32; 4] {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

fn clamp_box(b: [i32; 4], limit: [i32; 4]) -> [i32; 4] {
    [b[0].max(limit[0]), b[1].max(limit[1]), b[2].min(limit[2]), b[3].min(limit[3])]
}

/// Device-space centre and half axes when the path is exactly one full circle or ellipse.
fn whole_ellipse(cmds: &[PathCmd], xf: [f32; 6]) -> Option<[[f32; 2]; 3]> {
    let (one, rest) = cmds.split_first()?;
    if !rest.iter().all(|c| matches!(c, PathCmd::Close)) {
        return None;
    }
    let (c, r, rot, sweep) = match *one {
        PathCmd::Circle { c, r, sweep, .. } => (c, [r, r], 0.0f32, sweep),
        PathCmd::Ellipse { c, r, rot, sweep, .. } => (c, r, rot, sweep),
        _ => return None,
    };
    let (s, k) = rot.sin_cos();
    let axis = |x: f32, y: f32| [xf[0] * x + xf[2] * y, xf[1] * x + xf[3] * y];
    let out = [apply_affine(xf, c), axis(r[0] * k, r[0] * s), axis(-r[1] * s, r[1] * k)];
    (sweep.abs() >= std::f32::consts::TAU - 1e-4 && out.iter().flatten().all(|v| v.is_finite())).then_some(out)
}

/// The pixels of a mitered rectangle outline as disjoint boxes: top, bottom, left, right.
fn ring_rects(b: [f32; 4], half: f32, limit: [i32; 4]) -> [[i32; 4]; 4] {
    let o = clamp_box([first(b[0] - half), first(b[1] - half), after(b[2] + half), after(b[3] + half)], limit);
    let hole = clamp_box([after(b[0] + half), after(b[1] + half), first(b[2] - half), first(b[3] - half)], limit);
    if hole[0] >= hole[2] || hole[1] >= hole[3] {
        return [o, [0; 4], [0; 4], [0; 4]];
    }
    [[o[0], o[1], o[2], hole[1]], [o[0], hole[3], o[2], o[3]], [o[0], hole[1], hole[0], hole[3]], [hole[2], hole[1], o[2], hole[3]]]
}

/// Paint colour (straight alpha) at a device-space point. Gradients are evaluated in user space,
/// so they follow the CTM like the geometry does.
fn sample(paint: &Paint, inv: [f32; 6], x: f32, y: f32) -> [f32; 4] {
    let user = || apply_affine(inv, [x, y]);
    match paint {
        Paint::Solid(c) => [c.r, c.g, c.b, c.a],
        Paint::Linear(g) => {
            let u = user();
            let (vx, vy) = (g.x1 - g.x0, g.y1 - g.y0);
            let len2 = (vx * vx + vy * vy).max(1e-12);
            gradient_at(&g.stops, (((u[0] - g.x0) * vx + (u[1] - g.y0) * vy) / len2).clamp(0.0, 1.0))
        }
        Paint::Radial(g) => {
            let u = user();
            gradient_at(&g.stops, radial_t(g, u[0], u[1]))
        }
        Paint::Conic(g) => {
            let u = user();
            conic_at(&g.stops, u[0] - g.x, u[1] - g.y, g.start)
        }
    }
}

// ---- path flattening ------------------------------------------------------------------------

fn sweep_of(a0: f32, a1: f32, ccw: bool) -> f32 {
    const TAU: f32 = std::f32::consts::TAU;
    if ccw {
        let mut s = -(a0 - a1).rem_euclid(TAU);
        if s == 0.0 && a0 != a1 {
            s = -TAU;
        }
        s
    } else {
        let mut s = (a1 - a0).rem_euclid(TAU);
        if s == 0.0 && a0 != a1 {
            s = TAU;
        }
        s
    }
}

fn arc_points(c: [f32; 2], r: [f32; 2], rot: f32, a0: f32, sweep: f32) -> Vec<[f32; 2]> {
    let approx = (sweep.abs() * r[0].max(r[1]) * 0.5)
        .ceil()
        .clamp(8.0, 512.0) as usize;
    let (cr, sr) = (rot.cos(), rot.sin());
    (0..=approx)
        .map(|i| {
            let a = a0 + sweep * i as f32 / approx as f32;
            let (x, y) = (r[0] * a.cos(), r[1] * a.sin());
            [c[0] + x * cr - y * sr, c[1] + x * sr + y * cr]
        })
        .collect()
}

fn flatten(cmds: &[PathCmd]) -> Vec<Subpath> {
    let mut out: Vec<Subpath> = Vec::new();
    let mut cur: Option<Subpath> = None;
    let flush = |cur: &mut Option<Subpath>, out: &mut Vec<Subpath>| {
        if let Some(s) = cur.take() {
            if !s.pts.is_empty() {
                out.push(s);
            }
        }
    };
    for cmd in cmds {
        match cmd {
            PathCmd::Move(p) => {
                flush(&mut cur, &mut out);
                cur = Some(Subpath {
                    pts: vec![*p],
                    closed: false,
                });
            }
            PathCmd::Line(p) => match &mut cur {
                Some(s) => s.pts.push(*p),
                None => {
                    cur = Some(Subpath {
                        pts: vec![*p],
                        closed: false,
                    })
                }
            },
            PathCmd::Rect([x, y, w, h]) => {
                flush(&mut cur, &mut out);
                out.push(Subpath {
                    pts: vec![[*x, *y], [*x + *w, *y], [*x + *w, *y + *h], [*x, *y + *h]],
                    closed: true,
                });
                cur = Some(Subpath {
                    pts: vec![[*x, *y]],
                    closed: false,
                });
            }
            PathCmd::Circle { c, r, a0, sweep } => {
                let pts = arc_points(*c, [*r, *r], 0.0, *a0, *sweep);
                push_arc(
                    &mut cur,
                    &mut out,
                    pts,
                    sweep.abs() >= std::f32::consts::TAU - 1e-4,
                );
            }
            PathCmd::Ellipse {
                c,
                r,
                rot,
                a0,
                sweep,
            } => {
                let pts = arc_points(*c, *r, *rot, *a0, *sweep);
                push_arc(
                    &mut cur,
                    &mut out,
                    pts,
                    sweep.abs() >= std::f32::consts::TAU - 1e-4,
                );
            }
            PathCmd::Quadratic(c, p) => {
                // The same curve as a cubic.
                let a = curve_start(&mut cur, *c);
                let mid = |q: [f32; 2]| [q[0] + (c[0] - q[0]) * 2.0 / 3.0, q[1] + (c[1] - q[1]) * 2.0 / 3.0];
                push_cubic(&mut cur, a, mid(a), mid(*p), *p);
            }
            PathCmd::Cubic(b, c, p) => {
                let a = curve_start(&mut cur, *b);
                push_cubic(&mut cur, a, *b, *c, *p);
            }
            PathCmd::Close => {
                if let Some(s) = &mut cur {
                    s.closed = true;
                    flush(&mut cur, &mut out);
                }
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

/// Current point, or the first control point when the subpath is empty (per spec).
fn curve_start(cur: &mut Option<Subpath>, control: [f32; 2]) -> [f32; 2] {
    let s = cur.get_or_insert_with(|| Subpath { pts: vec![control], closed: false });
    *s.pts.last().unwrap_or(&control)
}

fn push_cubic(cur: &mut Option<Subpath>, a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) {
    let Some(s) = cur else { return };
    let len = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
    // About one segment per four units of control polygon.
    let n = ((len(a, b) + len(b, c) + len(c, d)) / 4.0).ceil().clamp(8.0, 256.0) as usize;
    s.pts.extend((1..=n).map(|i| {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        [0, 1].map(|k| w[0] * a[k] + w[1] * b[k] + w[2] * c[k] + w[3] * d[k])
    }));
}

fn push_arc(cur: &mut Option<Subpath>, out: &mut Vec<Subpath>, mut pts: Vec<[f32; 2]>, full: bool) {
    match cur {
        Some(s) if !s.pts.is_empty() => {
            let last = *s.pts.last().unwrap();
            if (last[0] - pts[0][0]).abs() > 1e-6 || (last[1] - pts[0][1]).abs() > 1e-6 {
                s.pts.push(pts[0]);
            }
            s.pts.extend_from_slice(&pts[1..]);
            if full {
                s.closed = true;
                if let Some(done) = cur.take() {
                    out.push(done);
                }
            }
        }
        _ => {
            if let Some(s) = cur.take() {
                if !s.pts.is_empty() {
                    out.push(s);
                }
            }
            pts.pop();
            *cur = Some(Subpath { pts, closed: full });
            if full {
                if let Some(done) = cur.take() {
                    out.push(done);
                }
            }
        }
    }
}

// ---- geometry -------------------------------------------------------------------------------

fn mul_affine(a: [f32; 6], b: [f32; 6]) -> [f32; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn apply_affine(m: [f32; 6], p: [f32; 2]) -> [f32; 2] {
    [
        m[0] * p[0] + m[2] * p[1] + m[4],
        m[1] * p[0] + m[3] * p[1] + m[5],
    ]
}

fn invert_affine(m: [f32; 6]) -> Option<[f32; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    Some([
        m[3] / det,
        -m[1] / det,
        -m[2] / det,
        m[0] / det,
        (m[2] * m[5] - m[3] * m[4]) / det,
        (m[1] * m[4] - m[0] * m[5]) / det,
    ])
}

/// Two-circle radial interpolation: solve for `t` with `|P - (C0 + t*D)| = r0 + t*dr`.
/// Roots outside `[0,1]` clamp to the endpoint stops (the gradient extends past its end
/// circles with the terminal color, per spec); no real root keeps the endpoint nearest to
/// the point.
fn radial_t(g: &RadialGradient, ux: f32, uy: f32) -> f32 {
    let (dx, dy, dr) = (g.x1 - g.x0, g.y1 - g.y0, g.r1 - g.r0);
    let (qx, qy) = (ux - g.x0, uy - g.y0);
    let a = dx * dx + dy * dy - dr * dr;
    let b = -2.0 * (qx * dx + qy * dy + g.r0 * dr);
    let c = qx * qx + qy * qy - g.r0 * g.r0;
    if a.abs() < 1e-12 {
        if b.abs() < 1e-12 {
            return if c <= 0.0 { 0.0 } else { 1.0 };
        }
        return (-c / b).clamp(0.0, 1.0);
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        // Outside both cones: hold the nearer endpoint.
        return if b > 0.0 { 0.0 } else { 1.0 };
    }
    let root = disc.sqrt();
    let (t0, t1) = ((-b - root) / (2.0 * a), (-b + root) / (2.0 * a));
    // The larger root is the far intersection the paint actually reaches.
    t1.max(t0).clamp(0.0, 1.0)
}

/// Conic sweep: angle of `(dx, dy)` relative to `start`, normalized to `[0,1)`, then
/// interpolated with wraparound (the last stop blends back into the first across 1→0).
fn conic_at(stops: &[(f32, Color)], dx: f32, dy: f32, start: f32) -> [f32; 4] {
    if stops.is_empty() {
        return [0.0, 0.0, 0.0, 0.0];
    }
    // Spec angles run clockwise from 12 o'clock; `atan2` runs counter-clockwise from 3
    // o'clock, so rotate by a quarter turn and mirror.
    let mut t = (std::f32::consts::FRAC_PI_2 - dy.atan2(dx) - start)
        / std::f32::consts::TAU;
    t = t.rem_euclid(1.0);
    if t <= stops[0].0 {
        let c = stops[0].1;
        return [c.r, c.g, c.b, c.a];
    }
    for w in stops.windows(2) {
        let ((t0, c0), (t1, c1)) = (w[0], w[1]);
        if t <= t1 {
            let k = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
            return [
                c0.r + (c1.r - c0.r) * k,
                c0.g + (c1.g - c0.g) * k,
                c0.b + (c1.b - c0.b) * k,
                c0.a + (c1.a - c0.a) * k,
            ];
        }
    }
    // Wrap: last stop → first stop across the seam.
    let (last, first) = (*stops.last().unwrap(), stops[0]);
    let span = 1.0 - last.0 + first.0;
    let k = if span > 1e-9 { (t - last.0) / span } else { 1.0 };
    let (c0, c1) = (last.1, first.1);
    [
        c0.r + (c1.r - c0.r) * k,
        c0.g + (c1.g - c0.g) * k,
        c0.b + (c1.b - c0.b) * k,
        c0.a + (c1.a - c0.a) * k,
    ]
}

fn gradient_at(stops: &[(f32, Color)], t: f32) -> [f32; 4] {
    if stops.is_empty() {
        return [0.0, 0.0, 0.0, 0.0];
    }
    if t <= stops[0].0 {
        let c = stops[0].1;
        return [c.r, c.g, c.b, c.a];
    }
    for w in stops.windows(2) {
        let ((t0, c0), (t1, c1)) = (w[0], w[1]);
        if t <= t1 {
            let k = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
            return [
                c0.r + (c1.r - c0.r) * k,
                c0.g + (c1.g - c0.g) * k,
                c0.b + (c1.b - c0.b) * k,
                c0.a + (c1.a - c0.a) * k,
            ];
        }
    }
    let c = stops.last().unwrap().1;
    [c.r, c.g, c.b, c.a]
}

/// Separable sliding-window box blur of a coverage mask (edge-clamped), used for canvas
/// shadows. `r = 0` returns the input unchanged.
fn box_blur(src: &[f32], w: u32, h: u32, r: u32) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let (w, h) = (w as usize, h as usize);
    let n = (2 * r as usize + 1) as f32;
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let mut acc = 0.0f32;
        for x in 0..=(2 * r as usize) {
            let xs = (x as i32 - r as i32).clamp(0, w as i32 - 1) as usize;
            acc += src[y * w + xs];
        }
        for x in 0..w {
            tmp[y * w + x] = acc / n;
            let xa = (x as i32 - r as i32).clamp(0, w as i32 - 1) as usize;
            let xb = (x as i32 + r as i32 + 1).clamp(0, w as i32 - 1) as usize;
            acc += src[y * w + xb] - src[y * w + xa];
        }
    }
    let mut out = vec![0.0f32; w * h];
    for x in 0..w {
        let mut acc = 0.0f32;
        for y in 0..=(2 * r as usize) {
            let ys = (y as i32 - r as i32).clamp(0, h as i32 - 1) as usize;
            acc += tmp[ys * w + x];
        }
        for y in 0..h {
            out[y * w + x] = acc / n;
            let ya = (y as i32 - r as i32).clamp(0, h as i32 - 1) as usize;
            let yb = (y as i32 + r as i32 + 1).clamp(0, h as i32 - 1) as usize;
            acc += tmp[yb * w + x] - tmp[ya * w + x];
        }
    }
    out
}

/// `globalCompositeOperation` values the CPU rasterizer implements. The non-separable
/// CSS/Canvas blend modes (hue, saturation, color, luminosity) are accepted by the
/// setter but fall back to source-over — see COMPATIBILITY.md.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CompositeOp {
    #[default]
    SourceOver,
    Copy,
    SourceIn,
    SourceOut,
    SourceAtop,
    DestinationIn,
    DestinationOut,
    DestinationAtop,
    Xor,
    Lighter,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
}

impl CompositeOp {
    pub fn parse(s: &str) -> CompositeOp {
        match s.trim().to_ascii_lowercase().as_str() {
            "copy" => CompositeOp::Copy,
            "source-in" => CompositeOp::SourceIn,
            "source-out" => CompositeOp::SourceOut,
            "source-atop" => CompositeOp::SourceAtop,
            "destination-in" => CompositeOp::DestinationIn,
            "destination-out" => CompositeOp::DestinationOut,
            "destination-atop" => CompositeOp::DestinationAtop,
            "xor" => CompositeOp::Xor,
            "lighter" => CompositeOp::Lighter,
            "multiply" => CompositeOp::Multiply,
            "screen" => CompositeOp::Screen,
            "overlay" => CompositeOp::Overlay,
            "darken" => CompositeOp::Darken,
            "lighten" => CompositeOp::Lighten,
            "color-dodge" => CompositeOp::ColorDodge,
            "color-burn" => CompositeOp::ColorBurn,
            "hard-light" => CompositeOp::HardLight,
            "soft-light" => CompositeOp::SoftLight,
            "difference" => CompositeOp::Difference,
            "exclusion" => CompositeOp::Exclusion,
            // Non-separable modes and unknown values: feature-detectable fallback.
            _ => CompositeOp::SourceOver,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            CompositeOp::SourceOver => "source-over",
            CompositeOp::Copy => "copy",
            CompositeOp::SourceIn => "source-in",
            CompositeOp::SourceOut => "source-out",
            CompositeOp::SourceAtop => "source-atop",
            CompositeOp::DestinationIn => "destination-in",
            CompositeOp::DestinationOut => "destination-out",
            CompositeOp::DestinationAtop => "destination-atop",
            CompositeOp::Xor => "xor",
            CompositeOp::Lighter => "lighter",
            CompositeOp::Multiply => "multiply",
            CompositeOp::Screen => "screen",
            CompositeOp::Overlay => "overlay",
            CompositeOp::Darken => "darken",
            CompositeOp::Lighten => "lighten",
            CompositeOp::ColorDodge => "color-dodge",
            CompositeOp::ColorBurn => "color-burn",
            CompositeOp::HardLight => "hard-light",
            CompositeOp::SoftLight => "soft-light",
            CompositeOp::Difference => "difference",
            CompositeOp::Exclusion => "exclusion",
        }
    }
}

fn blend_fn(cb: f32, cs: f32, op: CompositeOp) -> f32 {
    match op {
        CompositeOp::Multiply => cb * cs,
        CompositeOp::Screen => cb + cs - cb * cs,
        CompositeOp::Overlay => blend_fn(cs, cb, CompositeOp::HardLight),
        CompositeOp::HardLight => {
            if cs <= 0.5 { 2.0 * cb * cs } else { 1.0 - 2.0 * (1.0 - cb) * (1.0 - cs) }
        }
        CompositeOp::Darken => cb.min(cs),
        CompositeOp::Lighten => cb.max(cs),
        CompositeOp::ColorDodge => {
            if cb <= 0.0 { 0.0 } else if cs >= 1.0 { 1.0 } else { (cb / (1.0 - cs)).min(1.0) }
        }
        CompositeOp::ColorBurn => {
            if cb >= 1.0 { 1.0 } else if cs <= 0.0 { 0.0 } else { 1.0 - ((1.0 - cb) / cs).min(1.0) }
        }
        CompositeOp::SoftLight => {
            let d = if cb <= 0.25 { ((16.0 * cb - 12.0) * cb + 4.0) * cb } else { cb.sqrt() };
            if cs <= 0.5 { cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb) } else { cb + (2.0 * cs - 1.0) * (d - cb) }
        }
        CompositeOp::Difference => (cb - cs).abs(),
        CompositeOp::Exclusion => cb + cs - 2.0 * cb * cs,
        _ => cs,
    }
}

/// Blend straight-alpha `src` (alpha already includes `globalAlpha`) into `dst`
/// using the current `globalCompositeOperation`.
fn blend(dst: &mut [u8], op: CompositeOp, r: f32, g: f32, b: f32, a: f32) {
    let a = a.clamp(0.0, 1.0);
    let (dr, dg, db, da) = (
        dst[0] as f32 / 255.0,
        dst[1] as f32 / 255.0,
        dst[2] as f32 / 255.0,
        dst[3] as f32 / 255.0,
    );
    let m1 = 1.0 - a;
    let mda = 1.0 - da;
    // `co` is premultiplied output colour, `ao` output alpha.
    let (co, ao) = match op {
        CompositeOp::SourceOver => (
            [r * a + dr * da * m1, g * a + dg * da * m1, b * a + db * da * m1],
            a + da * m1,
        ),
        CompositeOp::Copy => ([r * a, g * a, b * a], a),
        CompositeOp::SourceIn => ([r * a * da, g * a * da, b * a * da], a * da),
        CompositeOp::SourceOut => ([r * a * mda, g * a * mda, b * a * mda], a * mda),
        CompositeOp::SourceAtop => (
            [r * a * da + dr * da * m1, g * a * da + dg * da * m1, b * a * da + db * da * m1],
            da,
        ),
        CompositeOp::DestinationIn => ([dr * da * a, dg * da * a, db * da * a], da * a),
        CompositeOp::DestinationOut => ([dr * da * m1, dg * da * m1, db * da * m1], da * m1),
        CompositeOp::DestinationAtop => (
            [dr * da * a + r * a * mda, dg * da * a + g * a * mda, db * da * a + b * a * mda],
            a,
        ),
        CompositeOp::Xor => (
            [r * a * mda + dr * da * m1, g * a * mda + dg * da * m1, b * a * mda + db * da * m1],
            a + da - 2.0 * a * da,
        ),
        CompositeOp::Lighter => (
            [(r * a + dr * da).min(1.0), (g * a + dg * da).min(1.0), (b * a + db * da).min(1.0)],
            (a + da).min(1.0),
        ),
        op => {
            let sr = blend_fn(dr, r, op);
            let sg = blend_fn(dg, g, op);
            let sb = blend_fn(db, b, op);
            (
                [
                    r * a * mda + dr * da * m1 + sr * a * da,
                    g * a * mda + dg * da * m1 + sg * a * da,
                    b * a * mda + db * da * m1 + sb * a * da,
                ],
                a + da * m1,
            )
        }
    };
    if ao <= 0.0 {
        dst.copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    let enc = |v: f32| (v / ao * 255.0).round().clamp(0.0, 255.0) as u8;
    dst[0] = enc(co[0]);
    dst[1] = enc(co[1]);
    dst[2] = enc(co[2]);
    dst[3] = (ao * 255.0).round().clamp(0.0, 255.0) as u8;
}

// ---- CSS color parsing (subset) -----------------------------------------------------------------

/// Parse the color syntax this context accepts: `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`,
/// `rgb()`/`rgba()` (numbers or percentages), and the named colors below. Anything else
/// (`hsl()`, `lab()`, `color()`, system colors, …) is `None` — see the unsupported list.
pub fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        let d = |c: char| c.to_digit(16).map(|v| v as f32 / 15.0);
        let b = |a: char, b: char| {
            u8::from_str_radix(&format!("{a}{b}"), 16)
                .ok()
                .map(|v| v as f32 / 255.0)
        };
        let ch: Vec<char> = hex.chars().collect();
        return match ch.len() {
            3 => Some(Color::rgba(d(ch[0])?, d(ch[1])?, d(ch[2])?, 1.0)),
            4 => Some(Color::rgba(d(ch[0])?, d(ch[1])?, d(ch[2])?, d(ch[3])?)),
            6 => Some(Color::rgba(
                b(ch[0], ch[1])?,
                b(ch[2], ch[3])?,
                b(ch[4], ch[5])?,
                1.0,
            )),
            8 => Some(Color::rgba(
                b(ch[0], ch[1])?,
                b(ch[2], ch[3])?,
                b(ch[4], ch[5])?,
                b(ch[6], ch[7])?,
            )),
            _ => None,
        };
    }
    let low = s.to_ascii_lowercase();
    if let Some(inner) = low
        .strip_prefix("rgba(")
        .or_else(|| low.strip_prefix("rgb("))
    {
        let inner = inner.strip_suffix(')')?;
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 3 && parts.len() != 4 {
            return None;
        }
        let comp = |v: &str| {
            if let Some(p) = v.strip_suffix('%') {
                p.trim().parse::<f32>().ok().map(|n| n / 100.0)
            } else {
                v.parse::<f32>().ok().map(|n| n / 255.0)
            }
        };
        let a = match parts.get(3) {
            None => 1.0,
            Some(v) => {
                if let Some(p) = v.strip_suffix('%') {
                    p.trim().parse::<f32>().ok()? / 100.0
                } else {
                    v.parse::<f32>().ok()?
                }
            }
        };
        // Space-separated `rgb(1 2 3 / .5)` is not in the subset.
        if parts.iter().any(|p| p.contains(' ')) {
            return None;
        }
        return Some(Color::rgba(
            comp(parts[0])?,
            comp(parts[1])?,
            comp(parts[2])?,
            a.clamp(0.0, 1.0),
        ));
    }
    Some(match low.as_str() {
        "transparent" => Color::TRANSPARENT,
        "black" => Color::BLACK,
        "white" => Color::WHITE,
        "red" => Color::from_u8(255, 0, 0, 1.0),
        "lime" => Color::from_u8(0, 255, 0, 1.0),
        "blue" => Color::from_u8(0, 0, 255, 1.0),
        "yellow" => Color::from_u8(255, 255, 0, 1.0),
        "cyan" | "aqua" => Color::from_u8(0, 255, 255, 1.0),
        "magenta" | "fuchsia" => Color::from_u8(255, 0, 255, 1.0),
        "gray" | "grey" => Color::from_u8(128, 128, 128, 1.0),
        "silver" => Color::from_u8(192, 192, 192, 1.0),
        "maroon" => Color::from_u8(128, 0, 0, 1.0),
        "olive" => Color::from_u8(128, 128, 0, 1.0),
        "green" => Color::from_u8(0, 128, 0, 1.0),
        "purple" => Color::from_u8(128, 0, 128, 1.0),
        "teal" => Color::from_u8(0, 128, 128, 1.0),
        "navy" => Color::from_u8(0, 0, 128, 1.0),
        "orange" => Color::from_u8(255, 165, 0, 1.0),
        "pink" => Color::from_u8(255, 192, 203, 1.0),
        "brown" => Color::from_u8(165, 42, 42, 1.0),
        _ => return None,
    })
}

pub fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Path handles are scoped to one JS host. Dropping the host also drops unfinalized paths.
#[derive(Default)]
pub struct PathStore {
    next: u64,
    paths: HashMap<u64, Path>,
}

impl PathStore {
    /// Create an empty path object.
    pub fn path_create(&mut self) -> u64 {
        self.next += 1;
        let id = self.next;
        self.paths.insert(id, Path::default());
        id
    }

    /// Clone a path object (`new Path2D(other)`). `None` for unknown ids.
    pub fn path_clone(&mut self, src: u64) -> Option<u64> {
        let cmds = self.paths.get(&src)?.clone();
        self.next += 1;
        let id = self.next;
        self.paths.insert(id, cmds);
        Some(id)
    }

    /// Drop a path object (`None` is fine — double drops are ignored).
    pub fn path_drop(&mut self, id: u64) {
        self.paths.remove(&id);
    }

    /// Build a path object. `false` for unknown ids.
    pub fn edit(&mut self, id: u64, f: impl FnOnce(&mut Path)) -> bool {
        self.paths.get_mut(&id).map(f).is_some()
    }
}

type Share = Rc<RefCell<CanvasGpu>>;

/// Bitmaps and invalidation belong to the engine. Painting and upload draining
/// run through shared engine references, on its owning thread.
#[derive(Default)]
pub struct CanvasStore {
    bitmaps: RefCell<HashMap<u32, Canvas2D>>,
    pending: RefCell<HashSet<u32>>,
    ctx: RefCell<Option<crate::GpuContext>>,
    /// Created by the first canvas large enough to need it.
    gpu: RefCell<Option<Share>>,
    min_area: std::cell::Cell<Option<u32>>,
    /// Canvases whose content is a texture drawn elsewhere (WebGPU), and whether it changed.
    external: RefCell<HashMap<u32, (External, bool)>>,
}

#[derive(Clone)]
struct External {
    view: wgpu::TextureView,
    size: (u32, u32),
    opaque: bool,
}

/// Draws elsewhere that sample `node` must see it as it was when they were issued, so they are
/// flushed before it changes. A canvas with pending work therefore never has pending readers.
fn flush_readers(bitmaps: &mut HashMap<u32, Canvas2D>, node: u32) {
    let readers = bitmaps.get_mut(&node).map(|c| std::mem::take(&mut c.readers)).unwrap_or_default();
    for r in readers {
        if let Some(g) = bitmaps.get_mut(&r).and_then(|c| c.gpu.as_mut()) {
            g.flush();
        }
    }
}

impl CanvasStore {
    fn min_area(&self) -> u32 {
        self.min_area.get().unwrap_or(gpu::MIN_AREA)
    }

    /// The shared GPU raster, for a canvas of this size.
    fn share_for(&self, w: u32, h: u32) -> Option<Share> {
        let mut gpu = self.gpu.borrow_mut();
        if gpu.is_none() && w as u64 * h as u64 >= self.min_area() as u64 {
            let ctx = self.ctx.borrow().clone()?;
            *gpu = CanvasGpu::new(ctx).map(|mut g| {
                g.min_area = self.min_area();
                Rc::new(RefCell::new(g))
            });
            if gpu.is_none() {
                self.ctx.take();
            }
        }
        gpu.clone()
    }

    pub fn with_canvas<R>(
        &self,
        node: u32,
        width: u32,
        height: u32,
        f: impl FnOnce(&mut Canvas2D) -> R,
    ) -> R {
        let mut bitmaps = self.bitmaps.borrow_mut();
        flush_readers(&mut bitmaps, node);
        let c = bitmaps.entry(node).or_insert_with(|| Canvas2D::new(0, 0));
        if c.size() != (width.min(MAX_CANVAS_DIM), height.min(MAX_CANVAS_DIM)) {
            c.share = self.share_for(width.min(MAX_CANVAS_DIM), height.min(MAX_CANVAS_DIM));
            c.resize(width, height);
        }
        f(c)
    }

    /// Inspect or read back a canvas. Drawing goes through [`CanvasStore::with_canvas`].
    pub fn read_canvas<T>(&self, node: u32, f: impl FnOnce(Option<&mut Canvas2D>) -> T) -> T {
        f(self.bitmaps.borrow_mut().get_mut(&node))
    }

    /// `drawImage` between canvases; a canvas may draw itself. Reads the source on the CPU only
    /// when the two live on different backends.
    pub fn draw_canvas(&self, src: u32, dst: u32, from: [f32; 4], to: [f32; 4]) {
        let mut bitmaps = self.bitmaps.borrow_mut();
        flush_readers(&mut bitmaps, dst);
        let Some(mut s) = bitmaps.remove(&src) else { return };
        if src == dst {
            if let Some(g) = &mut s.gpu {
                let tex = g.self_source();
                s.draw_tex(&tex, true, from, to);
            } else {
                let (px, size) = (s.pixels.clone(), s.size());
                s.draw_image(&px, size, None, from, to);
            }
        } else if let Some(d) = bitmaps.get_mut(&dst) {
            match (&d.gpu, &mut s.gpu) {
                (Some(_), Some(g)) => {
                    g.flush();
                    d.draw_tex(&g.source(), true, from, to);
                    if !s.readers.contains(&dst) {
                        s.readers.push(dst);
                    }
                }
                (Some(g), None) => {
                    let key = *s.snapshot.get_or_insert_with(|| g.shared().borrow_mut().snapshot_key());
                    d.draw_image(&s.pixels, s.size(), Some(key), from, to);
                }
                (None, _) => {
                    let size = s.size();
                    d.draw_image(&s.read_pixels(), size, None, from, to);
                    s.settle_backend();
                }
            }
        }
        bitmaps.insert(src, s);
    }

    /// Rasterize on this device from now on. Existing CPU canvases keep their pixels and move
    /// over; ones that lived on a previous (lost) device come back blank and are returned.
    pub fn attach_gpu(&self, ctx: crate::GpuContext) -> Vec<u32> {
        *self.ctx.borrow_mut() = Some(ctx);
        self.external.borrow_mut().clear();
        *self.gpu.borrow_mut() = None;
        let mut lost = Vec::new();
        for (n, c) in self.bitmaps.borrow_mut().iter_mut() {
            (c.share, c.snapshot) = (self.share_for(c.width, c.height), None);
            c.readers.clear();
            if c.gpu.is_some() {
                lost.push(*n);
                c.resize(c.width, c.height);
            } else {
                c.enter_gpu(false);
            }
        }
        lost
    }

    /// Pixels from which a canvas is accelerated (default 128×128).
    pub fn set_gpu_min_area(&self, area: u32) {
        self.min_area.set(Some(area));
        if let Some(g) = &*self.gpu.borrow() {
            g.borrow_mut().min_area = area;
        }
    }

    pub fn gpu_stats(&self) -> Option<gpu::CanvasGpuStats> {
        self.gpu.borrow().as_ref().map(|g| g.borrow().stats)
    }

    /// Node, size and backend of every bitmap, for DevTools.
    pub fn backends(&self) -> Vec<(u32, u32, u32, &'static str)> {
        let mut out: Vec<_> = self.bitmaps.borrow().iter().map(|(n, c)| (*n, c.width, c.height, c.backend())).collect();
        out.sort_unstable();
        out
    }

    /// Show `view` (premultiplied, or opaque) as the content of `node` in place of a bitmap.
    pub fn present(&self, node: u32, view: wgpu::TextureView, size: (u32, u32), opaque: bool) {
        self.external.borrow_mut().insert(node, (External { view, size, opaque }, true));
        self.bitmaps.borrow_mut().remove(&node);
        self.mark_dirty(node);
    }

    pub fn is_external(&self, node: u32) -> bool {
        self.external.borrow().contains_key(&node)
    }

    /// Back to the canvas's own bitmap.
    pub fn unpresent(&self, node: u32) {
        if self.external.borrow_mut().remove(&node).is_some() {
            if let Some(c) = self.bitmaps.borrow_mut().get_mut(&node) {
                c.mark_full();
            }
            self.mark_dirty(node);
        }
    }

    pub fn mark_dirty(&self, node: u32) {
        self.pending.borrow_mut().insert(node);
    }

    pub fn note_painted(&self, node: u32) {
        self.pending.borrow_mut().remove(&node);
    }

    pub fn pending_for(&self) -> Vec<u32> {
        self.pending.borrow().iter().copied().collect()
    }

    pub fn remove(&self, node: u32) -> bool {
        self.note_painted(node);
        self.external.borrow_mut().remove(&node);
        self.bitmaps.borrow_mut().remove(&node).is_some()
    }

    /// Record every canvas's pending draws and submit them in one command buffer.
    pub fn submit(&self) {
        let share = self.gpu.borrow().clone();
        if let Some(share) = share {
            for c in self.bitmaps.borrow_mut().values_mut() {
                c.readers.clear();
                if let Some(g) = &mut c.gpu {
                    g.flush();
                }
            }
            share.borrow_mut().submit();
        }
    }

    pub fn take_uploads(&self) -> Vec<CanvasUpload> {
        self.submit();
        let mut out = Vec::new();
        let mut external = self.external.borrow_mut();
        for (n, (e, fresh)) in external.iter_mut() {
            if std::mem::take(fresh) {
                out.push(CanvasUpload { node: *n, width: e.size.0, height: e.size.1, rgba: Vec::new(), dirty: None, view: Some(e.view.clone()), opaque: e.opaque });
            }
        }
        for (n, c) in self.bitmaps.borrow_mut().iter_mut().filter(|(n, _)| !external.contains_key(n)) {
            if let Some(r) = c.take_dirty() {
                out.push(CanvasUpload {
                    node: *n,
                    width: c.width,
                    height: c.height,
                    rgba: c.pixels.clone(),
                    dirty: Some(r),
                    view: c.gpu.as_ref().map(|g| g.view().clone()),
                    opaque: false,
                });
            }
        }
        out
    }
}

/// One upload per canvas with undischarged pixels. Clears dirty flags.
pub struct CanvasUpload {
    pub node: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub dirty: Option<[u32; 4]>,
    /// Texture of an accelerated canvas: nothing to upload, `rgba` is empty.
    pub view: Option<wgpu::TextureView>,
    /// Ignore the texture's alpha.
    pub opaque: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(c: &Canvas2D, x: u32, y: u32) -> [u8; 4] {
        let i = (y * c.width + x) as usize * 4;
        [
            c.pixels[i],
            c.pixels[i + 1],
            c.pixels[i + 2],
            c.pixels[i + 3],
        ]
    }

    #[test]
    fn fill_rect_paints_exact_pixels() {
        let mut c = Canvas2D::new(16, 16);
        c.set_fill(Paint::Solid(parse_color("#ff0000").unwrap()));
        c.fill_rect(2.0, 3.0, 4.0, 5.0);
        assert_eq!(px(&c, 0, 0), [0, 0, 0, 0]);
        assert_eq!(px(&c, 2, 3), [255, 0, 0, 255]);
        assert_eq!(px(&c, 5, 7), [255, 0, 0, 255]);
        assert_eq!(px(&c, 6, 3), [0, 0, 0, 0]);
        assert_eq!(px(&c, 2, 8), [0, 0, 0, 0]);
    }

    #[test]
    fn clear_rect_restores_transparency() {
        let mut c = Canvas2D::new(8, 8);
        c.set_fill(Paint::Solid(Color::WHITE));
        c.fill_rect(0.0, 0.0, 8.0, 8.0);
        c.clear_rect(2.0, 2.0, 4.0, 4.0);
        assert_eq!(px(&c, 0, 0), [255, 255, 255, 255]);
        assert_eq!(px(&c, 4, 4), [0, 0, 0, 0]);
    }

    #[test]
    fn global_alpha_blends_source_over() {
        let mut c = Canvas2D::new(4, 4);
        c.set_fill(Paint::Solid(parse_color("blue").unwrap()));
        c.fill_rect(0.0, 0.0, 4.0, 4.0);
        c.set_fill(Paint::Solid(parse_color("red").unwrap()));
        c.set_alpha(0.5);
        c.fill_rect(0.0, 0.0, 4.0, 4.0);
        let p = px(&c, 1, 1);
        assert!(
            (p[0] as i32 - 128).abs() <= 2 && p[2] >= 126 && p[2] <= 130,
            "{p:?}"
        );
        assert_eq!(p[3], 255);
        // Out-of-range alpha is ignored, not clamped.
        c.set_alpha(7.0);
        assert_eq!(c.alpha, 0.5);
    }

    #[test]
    fn path_fill_uses_nonzero_winding() {
        let mut c = Canvas2D::new(20, 20);
        c.set_fill(Paint::Solid(Color::BLACK));
        c.begin_path();
        c.move_to(2.0, 2.0);
        c.line_to(18.0, 2.0);
        c.line_to(10.0, 18.0);
        c.close_path();
        c.fill();
        assert_eq!(px(&c, 10, 6), [0, 0, 0, 255]);
        assert_eq!(px(&c, 1, 15), [0, 0, 0, 0]);
    }

    #[test]
    fn circle_arc_fills_disc() {
        let mut c = Canvas2D::new(24, 24);
        c.set_fill(Paint::Solid(parse_color("lime").unwrap()));
        c.begin_path();
        c.arc(12.0, 12.0, 8.0, 0.0, std::f32::consts::TAU, false)
            .unwrap();
        c.fill();
        assert_eq!(px(&c, 12, 12), [0, 255, 0, 255]);
        assert_eq!(px(&c, 0, 0), [0, 0, 0, 0]);
        assert!(c.arc(0.0, 0.0, -1.0, 0.0, 1.0, false).is_err());
    }

    #[test]
    fn translate_and_scale_move_paint() {
        let mut c = Canvas2D::new(20, 20);
        c.set_fill(Paint::Solid(Color::BLACK));
        c.transform([2.0, 0.0, 0.0, 2.0, 4.0, 4.0]);
        c.fill_rect(0.0, 0.0, 4.0, 4.0);
        assert_eq!(px(&c, 3, 3), [0, 0, 0, 0]);
        assert_eq!(px(&c, 5, 5), [0, 0, 0, 255]);
        assert_eq!(px(&c, 11, 11), [0, 0, 0, 255]);
        assert_eq!(px(&c, 12, 12), [0, 0, 0, 0]);
        // save/restore round-trips the CTM but not the path.
        c.save();
        c.transform([1.0, 0.0, 0.0, 1.0, 100.0, 0.0]);
        c.restore();
        c.begin_path();
        c.rect(0.0, 0.0, 1.0, 1.0);
        c.fill();
        assert_eq!(
            px(&c, 4, 4),
            [0, 0, 0, 255],
            "restored CTM paints at the pre-save offset"
        );
    }

    #[test]
    fn stroke_centers_on_the_path_with_caps() {
        let mut c = Canvas2D::new(20, 10);
        c.set_stroke(Paint::Solid(Color::BLACK));
        c.set_line_width(4.0);
        c.begin_path();
        c.move_to(2.0, 5.0);
        c.line_to(18.0, 5.0);
        c.stroke();
        assert_eq!(px(&c, 10, 5), [0, 0, 0, 255]);
        assert_eq!(
            px(&c, 10, 2),
            [0, 0, 0, 0],
            "butt caps stay inside the vertical band"
        );
        // Round caps extend past the endpoint.
        let mut r = Canvas2D::new(20, 10);
        r.set_stroke(Paint::Solid(Color::BLACK));
        r.set_line_width(4.0);
        r.set_line_cap(LineCap::Round);
        r.begin_path();
        r.move_to(4.0, 5.0);
        r.line_to(16.0, 5.0);
        r.stroke();
        assert_eq!(
            px(&r, 2, 5),
            [0, 0, 0, 255],
            "round cap reaches back past x=4"
        );
    }

    #[test]
    fn linear_gradient_interpolates_two_stops() {
        let mut c = Canvas2D::new(64, 4);
        c.set_fill(Paint::Linear(LinearGradient {
            x0: 0.0,
            y0: 0.0,
            x1: 64.0,
            y1: 0.0,
            stops: vec![(0.0, Color::BLACK), (1.0, Color::WHITE)],
        }));
        c.fill_rect(0.0, 0.0, 64.0, 4.0);
        let (a, b, d) = (px(&c, 1, 2)[0], px(&c, 32, 2)[0], px(&c, 62, 2)[0]);
        assert!(a < 24, "{a}");
        assert!((b as i32 - 130).abs() < 14, "{b}");
        assert!(d > 230, "{d}");
    }

    #[test]
    fn draw_image_copies_canvas_pixels() {
        let mut src = Canvas2D::new(4, 4);
        src.set_fill(Paint::Solid(parse_color("red").unwrap()));
        src.fill_rect(0.0, 0.0, 4.0, 4.0);
        let bits = src.pixels.clone();
        let mut dst = Canvas2D::new(8, 8);
        dst.draw_image(&bits, (4, 4), None, [0.0, 0.0, 4.0, 4.0], [2.0, 2.0, 4.0, 4.0]);
        assert_eq!(px(&dst, 0, 0), [0, 0, 0, 0]);
        assert_eq!(px(&dst, 3, 3), [255, 0, 0, 255]);
        assert_eq!(px(&dst, 5, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn image_data_round_trips() {
        let mut c = Canvas2D::new(6, 6);
        c.set_fill(Paint::Solid(parse_color("#123456").unwrap()));
        c.fill_rect(1.0, 1.0, 2.0, 2.0);
        let data = c.get_data(0, 0, 6, 6);
        assert_eq!(data.len(), 6 * 6 * 4);
        let mut d = Canvas2D::new(6, 6);
        d.put_data(&data, 6, 6, 0, 0);
        assert_eq!(d.pixels, c.pixels);
        // Out-of-bounds reads are transparent, not an error.
        assert_eq!(c.get_data(-4, -4, 2, 2), vec![0u8; 16]);
    }

    #[test]
    fn png_bytes_have_a_png_signature() {
        let mut c = Canvas2D::new(2, 2);
        c.set_fill(Paint::Solid(Color::WHITE));
        c.fill_rect(0.0, 0.0, 2.0, 2.0);
        let png = c.to_png_bytes().unwrap();
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert!(Canvas2D::new(0, 0).to_png_bytes().is_none());
    }

    #[test]
    fn color_subset_parses_and_rejects() {
        assert_eq!(parse_color("#f00"), Some(Color::from_u8(255, 0, 0, 1.0)));
        let half = parse_color("#ff000080").unwrap();
        assert!(
            (half.a - 128.0 / 255.0).abs() < 1e-6 && half.r == 1.0,
            "{half:?}"
        );
        assert_eq!(
            parse_color("rgba(0, 255, 0, 0.5)").map(|c| (c.g, c.a)),
            Some((1.0, 0.5))
        );
        assert_eq!(parse_color("transparent"), Some(Color::TRANSPARENT));
        assert!(
            parse_color("hsl(0, 100%, 50%)").is_none(),
            "hsl is out of subset"
        );
        assert!(parse_color("notacolor").is_none());
    }

    #[test]
    fn store_and_pending_track_one_canvas() {
        let store = CanvasStore::default();
        store.with_canvas(7, 4, 4, |c| {
            c.set_fill(Paint::Solid(Color::BLACK));
            c.fill_rect(0.0, 0.0, 4.0, 4.0);
            store.mark_dirty(7);
        });
        assert_eq!(store.pending_for(), vec![7]);
        store.note_painted(7);
        assert!(store.pending_for().is_empty());
        let ups = store.take_uploads();
        assert_eq!(ups.len(), 1);
        assert_eq!((ups[0].width, ups[0].height), (4, 4));
        assert!(
            store.take_uploads().is_empty(),
            "dirty flags are discharged by the upload"
        );
        assert!(store.remove(7));
        store.read_canvas(7, |c| assert!(c.is_none()));
    }

    #[test]
    fn radial_gradient_interpolates_center_to_edge() {
        let mut c = Canvas2D::new(64, 64);
        c.set_fill(Paint::Radial(RadialGradient {
            x0: 32.0,
            y0: 32.0,
            r0: 2.0,
            x1: 32.0,
            y1: 32.0,
            r1: 30.0,
            stops: vec![(0.0, Color::WHITE), (1.0, Color::BLACK)],
        }));
        c.fill_rect(0.0, 0.0, 64.0, 64.0);
        assert_eq!(px(&c, 32, 32), [255, 255, 255, 255]);
        assert_eq!(px(&c, 0, 0), [0, 0, 0, 255]);
        let mid = px(&c, 32, 47)[0];
        assert!((mid as i32 - 128).abs() < 30, "mid-radius is gray: {mid}");
    }

    #[test]
    fn conic_gradient_sweeps_around_center() {
        let mut c = Canvas2D::new(64, 64);
        c.set_fill(Paint::Conic(ConicGradient {
            x: 32.0,
            y: 32.0,
            start: 0.0,
            stops: vec![(0.0, Color::from_u8(255, 0, 0, 1.0)), (1.0, Color::from_u8(0, 0, 255, 1.0))],
        }));
        c.fill_rect(0.0, 0.0, 64.0, 64.0);
        // Directly below the center (t = 0) holds the first stop; elsewhere blends.
        let below = px(&c, 32, 48);
        assert!(below[0] > 200 && below[2] < 60, "{below:?}");
        let right = px(&c, 48, 32);
        assert!(
            right[0] > 100 && right[0] < 220 && right[2] > 30 && right[2] < 160,
            "quarter turn blends red into blue: {right:?}"
        );
        assert_ne!(below, right);
    }

    #[test]
    fn clip_intersects_and_restores() {
        let mut c = Canvas2D::new(20, 20);
        c.set_fill(Paint::Solid(Color::from_u8(0, 255, 0, 1.0)));
        c.save();
        c.begin_path();
        c.rect(2.0, 2.0, 6.0, 6.0);
        c.clip();
        c.fill_rect(0.0, 0.0, 20.0, 20.0);
        assert_eq!(px(&c, 4, 4), [0, 255, 0, 255]);
        assert_eq!(px(&c, 12, 12), [0, 0, 0, 0]);
        // A second clip intersects with the first (empty intersection paints nothing).
        c.begin_path();
        c.rect(10.0, 10.0, 6.0, 6.0);
        c.clip();
        c.fill_rect(0.0, 0.0, 20.0, 20.0);
        assert_eq!(px(&c, 4, 4), [0, 255, 0, 255], "disjoint clip paints nothing new");
        c.restore();
        c.fill_rect(0.0, 0.0, 20.0, 20.0);
        assert_eq!(px(&c, 12, 12), [0, 255, 0, 255], "restore drops the clip stack");
    }

    #[test]
    fn evenodd_fill_leaves_holes() {
        let mut c = Canvas2D::new(20, 20);
        c.set_fill(Paint::Solid(Color::from_u8(255, 0, 255, 1.0)));
        let mut paths = PathStore::default();
        let id = paths.path_create();
        assert!(paths.edit(id, |p| p.rect(0.0, 0.0, 20.0, 20.0)));
        assert!(paths.edit(id, |p| p.rect(5.0, 5.0, 10.0, 10.0)));
        c.fill_with(&paths, id, false).unwrap();
        assert_eq!(px(&c, 10, 10), [255, 0, 255, 255], "nonzero fills the hole");
        let mut d = Canvas2D::new(20, 20);
        d.set_fill(Paint::Solid(Color::from_u8(255, 0, 255, 1.0)));
        d.fill_with(&paths, id, true).unwrap();
        assert_eq!(px(&d, 10, 10), [0, 0, 0, 0], "evenodd leaves the hole");
        assert_eq!(px(&d, 2, 2), [255, 0, 255, 255]);
        // Unknown ids and bad radii are errors, not panics.
        assert!(c.fill_with(&paths, 0xDEAD_BEEF, false).is_err());
        assert!(c.stroke_with(&paths, 0xDEAD_BEEF).is_err());
        assert!(c.clip_with(&paths, 0xDEAD_BEEF, false).is_err());
        assert!(Path::default().arc(0.0, 0.0, -1.0, 0.0, 1.0, false).is_err());
        // Clone round-trips the commands.
        let id2 = paths.path_clone(id).unwrap();
        assert!(paths.edit(id2, |p| p.close()));
        paths.path_drop(id);
        paths.path_drop(id2);
        assert!(paths.path_clone(id).is_none(), "dropped ids are gone");
    }

    #[test]
    fn path_objects_stroke_and_clip() {
        let mut c = Canvas2D::new(24, 24);
        c.set_stroke(Paint::Solid(Color::BLACK));
        c.set_line_width(4.0);
        let mut paths = PathStore::default();
        let id = paths.path_create();
        assert!(paths.edit(id, |p| p.move_to(2.0, 12.0)));
        assert!(paths.edit(id, |p| p.line_to(22.0, 12.0)));
        c.stroke_with(&paths, id).unwrap();
        assert_eq!(px(&c, 12, 12), [0, 0, 0, 255]);
        paths.path_drop(id);
        // Clip through a Path2D id.
        let mut d = Canvas2D::new(16, 16);
        d.set_fill(Paint::Solid(Color::WHITE));
        let cid = paths.path_create();
        assert!(paths.edit(cid, |p| p.rect(0.0, 0.0, 4.0, 4.0)));
        d.clip_with(&paths, cid, false).unwrap();
        d.fill_rect(0.0, 0.0, 16.0, 16.0);
        assert_eq!(px(&d, 2, 2), [255, 255, 255, 255]);
        assert_eq!(px(&d, 8, 8), [0, 0, 0, 0]);
        paths.path_drop(cid);
    }

    #[test]
    fn shadow_offsets_and_blurs_under_the_shape() {
        // Hard offset shadow.
        let mut c = Canvas2D::new(20, 12);
        c.set_fill(Paint::Solid(Color::from_u8(0, 0, 255, 1.0)));
        c.set_shadow_color(Color::from_u8(255, 0, 0, 1.0));
        c.set_shadow_offset(8.0, 0.0);
        c.fill_rect(2.0, 2.0, 4.0, 4.0);
        assert_eq!(px(&c, 3, 4), [0, 0, 255, 255], "shape on top");
        assert_eq!(px(&c, 11, 4), [255, 0, 0, 255], "offset shadow beside it");
        assert_eq!(px(&c, 18, 4), [0, 0, 0, 0]);
        // Blur spreads the shadow past the shape bounds.
        let mut b = Canvas2D::new(24, 12);
        b.set_fill(Paint::Solid(Color::WHITE));
        b.set_shadow_color(Color::from_u8(255, 0, 0, 1.0));
        b.set_shadow_blur(6.0);
        b.fill_rect(8.0, 2.0, 4.0, 4.0);
        assert_eq!(px(&b, 10, 4), [255, 255, 255, 255]);
        assert_ne!(px(&b, 5, 4), [0, 0, 0, 0], "blurred shadow reaches past the shape");
        // Save/restore round-trips shadow state; transparent shadows paint nothing extra.
        b.save();
        b.set_shadow_color(Color::TRANSPARENT);
        b.restore();
        assert_eq!(b.shadow_color, Color::from_u8(255, 0, 0, 1.0));
        c.set_shadow_color(Color::TRANSPARENT);
        c.clear_rect(0.0, 0.0, 20.0, 12.0);
        c.fill_rect(0.0, 0.0, 4.0, 4.0);
        assert_eq!(px(&c, 8, 2), [0, 0, 0, 0], "no shadow when the color is transparent");
    }

    #[test]
    fn glyph_blits_tint_clip_and_shadow() {
        // Synthetic 2x2 white mask with a fully transparent corner.
        let mut c = Canvas2D::new(8, 8);
        c.set_fill(Paint::Solid(Color::from_u8(0, 255, 0, 1.0)));
        c.draw_glyphs(
            &[PlacedGlyph {
                dx: 2,
                dy: 2,
                w: 2,
                h: 2,
                rgba: vec![255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0],
                is_color: false,
                slot: None,
            }],
            &Paint::Solid(Color::from_u8(0, 255, 0, 1.0)),
            1.0,
        );
        assert_eq!(px(&c, 2, 2), [0, 255, 0, 255]);
        assert_eq!(px(&c, 3, 3), [0, 0, 0, 0]);
        // Clipping cuts glyphs too.
        c.save();
        c.begin_path();
        c.rect(0.0, 0.0, 3.0, 8.0);
        c.clip();
        c.draw_glyphs(
            &[PlacedGlyph {
                dx: 2,
                dy: 4,
                w: 2,
                h: 2,
                rgba: vec![255; 16],
                is_color: false,
                slot: None,
            }],
            &Paint::Solid(Color::from_u8(0, 255, 0, 1.0)),
            1.0,
        );
        c.restore();
        assert_eq!(px(&c, 2, 4), [0, 255, 0, 255]);
        assert_eq!(px(&c, 3, 4), [0, 0, 0, 0], "right half clipped away");
    }

    #[test]
    fn font_shorthand_parses_and_rejects() {
        assert_eq!(
            parse_font("20px serif"),
            Some(CanvasFont {
                size: 20.0,
                families: vec!["serif".to_string()],
                weight: 400,
                italic: false,
            })
        );
        assert_eq!(
            parse_font("italic bold 16px \"Helvetica Neue\", Arial, sans-serif").map(|f| (f.size, f.weight, f.italic, f.families.len())),
            Some((16.0, 700, true, 3))
        );
        assert_eq!(parse_font("12pt serif").map(|f| f.size), Some(16.0));
        assert_eq!(parse_font("10px sans-serif").map(|f| f.size), Some(10.0));
        assert!(parse_font("bogus").is_none());
        assert!(parse_font("20px").is_none(), "family is required");
        assert!(parse_font("serif").is_none(), "size is required");
        assert!(parse_font("-4px serif").is_none());
        assert!(parse_font("").is_none());
        // Invalid setters keep the previous value.
        let mut c = Canvas2D::new(4, 4);
        c.set_font("20px serif").unwrap();
        assert!(c.set_font("bogus").is_err());
        assert_eq!(c.font().size, 20.0);
        c.set_text_align("center");
        c.set_text_align("sideways");
        assert_eq!(c.text_align(), CanvasTextAlign::Center);
        c.set_text_baseline("middle");
        c.set_text_baseline("upside-down");
        assert_eq!(c.text_baseline(), CanvasTextBaseline::Middle);
        c.set_shadow_blur(-3.0);
        assert_eq!(c.shadow_blur, 0.0);
    }

    #[test]
    fn curves_pass_through_their_midpoints() {
        let mut c = Canvas2D::new(64, 64);
        c.path_mut().move_to(4.0, 4.0);
        c.path_mut().quadratic_to(32.0, 60.0, 60.0, 4.0);
        c.fill();
        // The curve's apex is at y = 32.
        assert_eq!(px(&c, 32, 29)[3], 255);
        assert_eq!(px(&c, 32, 35)[3], 0);
        let mut d = Canvas2D::new(64, 64);
        d.path_mut().move_to(4.0, 4.0);
        d.path_mut().cubic_to(4.0, 44.0, 60.0, 44.0, 60.0, 4.0);
        d.fill();
        assert_eq!(px(&d, 32, 31)[3], 255);
        assert_eq!(px(&d, 32, 37)[3], 0);
    }

    #[test]
    fn gradients_with_a_transparent_stop_still_paint() {
        let mut c = Canvas2D::new(32, 4);
        c.set_fill(Paint::Linear(LinearGradient { x0: 0.0, y0: 0.0, x1: 32.0, y1: 0.0, stops: vec![(0.0, Color::WHITE), (1.0, Color::TRANSPARENT)] }));
        c.fill_rect(0.0, 0.0, 32.0, 4.0);
        assert!(px(&c, 1, 1)[3] > 230 && px(&c, 30, 1)[3] < 30);
    }

    #[test]
    fn porter_duff_modes_weigh_colour_by_coverage() {
        let mix = |mode: &str| {
            let mut c = Canvas2D::new(1, 1);
            c.set_fill(Paint::Solid(Color::rgba(0.0, 0.0, 1.0, 0.5)));
            c.fill_rect(0.0, 0.0, 1.0, 1.0);
            c.set_composite(CompositeOp::parse(mode));
            c.set_fill(Paint::Solid(Color::rgba(1.0, 0.0, 0.0, 0.5)));
            c.fill_rect(0.0, 0.0, 1.0, 1.0);
            px(&c, 0, 0)
        };
        for (mode, want) in [("source-in", [255, 0, 0, 64]), ("source-out", [255, 0, 0, 64]), ("destination-in", [0, 0, 255, 64]), ("destination-out", [0, 0, 255, 64]), ("source-atop", [127, 0, 128, 128])] {
            let got = mix(mode);
            assert!((0..4).all(|k| got[k].abs_diff(want[k]) <= 1), "{mode}: {got:?}");
        }
    }
}
