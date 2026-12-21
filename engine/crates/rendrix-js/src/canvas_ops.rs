//! Native Canvas 2D operations (A3, approved subset).
//!
//! The engine owns canvas bitmaps and the JS host owns its Path2D handles.
//! Each frame driver drains only its own engine's dirty bitmaps.
//!
//! Drawing arrives as one stream per script task (`canvas_batch`): the prelude appends numbers to
//! a `Float64Array` and hands it over before anything that reads a canvas, so a frame with
//! thousands of draws crosses into native code a handful of times.

use crate::engine_trait::Val;
use crate::host::{base64_encode, DomHost};
use rendrix_gfx::canvas::{
    self, Canvas2D, CanvasFont, CanvasTextAlign, CanvasTextBaseline, LineCap, LineJoin,
    LinearGradient, Paint, PlacedGlyph,
};
use rendrix_gfx::text::Paragraph;
use std::sync::Arc;

/// Largest `getImageData` rectangle, in pixels.
const MAX_READ: u64 = 1 << 26;

/// Route a `canvas_*` op. Returns `None` when `op` is not a canvas op (the host falls through
/// to its own arms); `Some(Err)` surfaces through `mut()` as a `DOMException`.
pub fn canvas_op(host: &DomHost, op: &str, args: &[Val]) -> Option<Result<Val, String>> {
    if !op.starts_with("canvas_") {
        return None;
    }
    Some(run(host, op, args))
}

fn run(host: &DomHost, op: &str, args: &[Val]) -> Result<Val, String> {
    match op {
        "canvas_batch" => {
            let words: Vec<f64> = args.first().and_then(|v| v.as_bytes()).unwrap_or(&[]).chunks_exact(8).map(|b| f64::from_ne_bytes(b.try_into().unwrap())).collect();
            let strings = match args.get(1) {
                Some(Val::List(l)) => l.as_slice(),
                _ => &[],
            };
            batch(host, &words, strings);
            Ok(Val::Undefined)
        }
        "canvas_ensure" => {
            let n = node(args, 0)?;
            let cpu = args.get(1).is_some_and(|v| v.as_bool());
            with(host, n, |c| {
                if cpu {
                    c.prefer_cpu();
                }
            })?;
            Ok(Val::Undefined)
        }
        "canvas_resize" => {
            let n = node(args, 0)?;
            with(host, n, |c| {
                let (w, h) = c.size();
                c.resize(w, h);
            })?;
            touch(host, n);
            Ok(Val::Undefined)
        }
        // Straight RGBA of a colour string, or null when it is outside the accepted syntax.
        "canvas_color" => Ok(match canvas::parse_color(str_of(args, 0)) {
            Some(c) => Val::List([c.r, c.g, c.b, c.a].iter().map(|v| Val::Num(*v as f64)).collect()),
            None => Val::Null,
        }),
        "canvas_font_ok" => Ok(Val::Bool(canvas::parse_font(str_of(args, 0)).is_some())),
        "canvas_composite_name" => Ok(Val::Str(canvas::CompositeOp::parse(str_of(args, 0)).as_str().to_string())),
        "canvas_backend" => {
            let n = node(args, 0)?;
            Ok(Val::Str(with(host, n, |c| c.backend())?.to_string()))
        }
        "canvas_measure_text" => {
            let n = node(args, 0)?;
            Ok(Val::Str(measure_text(host, n, str_of(args, 1))?))
        }
        "canvas_path_create" => Ok(Val::Num(host.paths.borrow_mut().path_create() as f64)),
        "canvas_path_clone" => {
            let src = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            host.paths
                .borrow_mut()
                .path_clone(src)
                .map(|id| Val::Num(id as f64))
                .ok_or_else(|| "InvalidStateError: unknown Path2D".to_string())
        }
        "canvas_get_data" => {
            let n = node(args, 0)?;
            let (x, y, w, h) = (num(args, 1) as i32, num(args, 2) as i32, num(args, 3), num(args, 4));
            if w <= 0.0 || h <= 0.0 {
                return Err("IndexSizeError: getImageData dimensions must be positive".to_string());
            }
            let (w, h) = (w as u32, h as u32);
            if w as u64 * h as u64 > MAX_READ {
                return Err("RangeError: getImageData rectangle is too large".to_string());
            }
            Ok(Val::Bytes(with(host, n, |c| c.get_data(x, y, w, h))?))
        }
        // Straight RGBA of a rectangle of a decoded image: url, x, y, w, h.
        "canvas_image_data" => {
            let e = host.engine.borrow().image_pixels(str_of(args, 0)).ok_or("InvalidStateError: the image has not loaded")?;
            let [x, y, w, h] = [1, 2, 3, 4].map(|i| num(args, i) as usize);
            if x + w > e.width as usize || y + h > e.height as usize {
                return Err("OperationError: the rectangle is outside the image".to_string());
            }
            let row = |r: usize| ((y + r) * e.width as usize + x) * 4;
            Ok(Val::Bytes((0..h).flat_map(|r| &e.rgba[row(r)..row(r) + w * 4]).copied().collect()))
        }
        "canvas_put_data" => {
            let n = node(args, 0)?;
            let data = args.get(1).and_then(|v| v.as_bytes()).ok_or("TypeError: putImageData needs pixel bytes")?;
            let (w, h) = (num(args, 2) as u32, num(args, 3) as u32);
            let (dx, dy) = (num(args, 4) as i32, num(args, 5) as i32);
            if (data.len() as u64) < w as u64 * h as u64 * 4 {
                return Err("IndexSizeError: putImageData payload is smaller than width*height*4".to_string());
            }
            with(host, n, |c| c.put_data(data, w, h, dx, dy))?;
            touch(host, n);
            Ok(Val::Undefined)
        }
        "canvas_data_url" => {
            let n = node(args, 0)?;
            Ok(Val::Str(match with(host, n, |c| c.to_png_bytes())? {
                Some(png) => format!("data:image/png;base64,{}", base64_encode(&png)),
                None => "data:,".to_string(),
            }))
        }
        _ => Err(format!("unknown native operation '{op}'")),
    }
}

/// Argument count of each stream opcode; the prelude's `canvasOp` table is the other half.
/// Opcodes from `PATH` on take a `Path2D` handle first and then act like `op - PATH`.
const ARGS: [usize; 41] = [
    1, // 0 select canvas
    0, 0, // 1 save, 2 restore
    0, 0, 2, 2, 4, 6, 8, 4, 6, // 3 begin/drop path, 4 close, 5 move, 6 line, 7 rect, 8 arc, 9 ellipse, 10 quadratic, 11 cubic
    6, 6, // 12 transform, 13 set transform
    4, 4, 1, 1, // 14 fill colour, 15 stroke colour, 16 fill gradient, 17 stroke gradient
    1, 1, 1, 1, 1, // 18 line width, 19 cap, 20 join, 21 alpha, 22 composite
    4, 1, 2, // 23 shadow colour, 24 shadow blur, 25 shadow offset
    1, 1, 1, // 26 font, 27 align, 28 baseline
    2, 1, 2, // 29 fill, 30 stroke, 31 clip
    4, 4, 4, // 32 fill rect, 33 stroke rect, 34 clear rect
    5, 9, 9, // 35 text, 36 draw canvas, 37 draw image
    0, 0, 0,
];
const PATH: usize = 100;

/// Replay a command stream. Commands for canvases that are gone are skipped.
fn batch(host: &DomHost, words: &[f64], strings: &[Val]) {
    let string = |v: f64| strings.get(v as usize).and_then(|s| s.as_str()).unwrap_or("");
    let mut at = 0;
    let mut n = None;
    let mut touched: Vec<u32> = Vec::new();
    while at < words.len() {
        let op = words[at] as usize;
        let end = at + 1 + if op >= PATH { 1 + ARGS.get(op - PATH).copied().unwrap_or(0) } else { ARGS.get(op).copied().unwrap_or(0) };
        let Some(a) = words.get(at + 1..end) else { return };
        match op {
            0 => n = Some(a[0] as u32),
            // Path 0 is the context's own path; `103` releases a `Path2D`.
            103 => {
                host.paths.borrow_mut().path_drop(a[0] as u64);
            }
            PATH.. => {
                host.paths.borrow_mut().edit(a[0] as u64, |p| path_cmd(p, op - PATH, &a[1..]));
            }
            35..=37 => {
                if let Some(n) = n {
                    let drawn = match op {
                        35 => fill_text(host, n, string(a[0]), a[1] as f32, a[2] as f32, (!a[3].is_nan()).then_some(a[3] as f32), a[4] != 0.0),
                        36 => draw_canvas(host, n, a[0] as u32, rect8(&a[1..])),
                        _ => draw_url(host, n, string(a[0]), rect8(&a[1..])),
                    };
                    if drawn.is_ok() && !touched.contains(&n) {
                        touched.push(n);
                    }
                }
            }
            _ => {
                // Everything up to the next command that needs the engine runs on one borrow.
                let Some(id) = n else {
                    at = end;
                    continue;
                };
                let paths = host.paths.borrow();
                let next = with(host, id, |c| {
                    let mut drawn = false;
                    while let Some(op) = words.get(at).map(|v| *v as usize).filter(|op| *op != 0 && *op < 35) {
                        let end = at + 1 + ARGS[op];
                        let Some(a) = words.get(at + 1..end) else { return (words.len(), drawn) };
                        drawn |= simple(c, &paths, op, a, &string);
                        at = end;
                    }
                    (at, drawn)
                });
                match next {
                    Ok((next, drawn)) => {
                        if drawn && !touched.contains(&id) {
                            touched.push(id);
                        }
                        at = next.max(at);
                    }
                    Err(_) => at = end,
                }
                continue;
            }
        }
        at = end;
    }
    for n in touched {
        touch(host, n);
    }
}

fn rect8(a: &[f64]) -> ([f32; 4], [f32; 4]) {
    let f = |i: usize| a[i] as f32;
    ([f(0), f(1), f(2), f(3)], [f(4), f(5), f(6), f(7)])
}

/// Path construction, shared by the context's current path and `Path2D`. Calls with a non-finite
/// argument are ignored, per spec; radii were checked in script.
fn path_cmd(p: &mut canvas::Path, op: usize, a: &[f64]) {
    if a.iter().any(|v| !v.is_finite()) {
        return;
    }
    let f = |i: usize| a[i] as f32;
    match op {
        3 => p.clear(),
        4 => p.close(),
        5 => p.move_to(f(0), f(1)),
        6 => p.line_to(f(0), f(1)),
        7 => p.rect(f(0), f(1), f(2), f(3)),
        8 => drop(p.arc(f(0), f(1), f(2), f(3), f(4), a[5] != 0.0)),
        9 => drop(p.ellipse(f(0), f(1), f(2), f(3), f(4), f(5), f(6), a[7] != 0.0)),
        10 => p.quadratic_to(f(0), f(1), f(2), f(3)),
        11 => p.cubic_to(f(0), f(1), f(2), f(3), f(4), f(5)),
        _ => {}
    }
}

/// One command that needs only the canvas. Returns whether it painted.
fn simple<'a>(c: &mut Canvas2D, paths: &canvas::PathStore, op: usize, a: &[f64], string: &impl Fn(f64) -> &'a str) -> bool {
    let f = |i: usize| a[i] as f32;
    let color = || rendrix_css::Color::rgba(f(0), f(1), f(2), f(3));
    let finite = a.iter().all(|v| v.is_finite());
    match op {
        1 => c.save(),
        2 => c.restore(),
        3..=11 => path_cmd(c.path_mut(), op, a),
        12 => c.transform([f(0), f(1), f(2), f(3), f(4), f(5)]),
        13 => c.set_transform([f(0), f(1), f(2), f(3), f(4), f(5)]),
        14 => c.set_fill(Paint::Solid(color())),
        15 => c.set_stroke(Paint::Solid(color())),
        16 | 17 => {
            if let Ok(p) = gradient_of(string(a[0])) {
                if op == 16 { c.set_fill(p) } else { c.set_stroke(p) }
            }
        }
        18 => c.set_line_width(f(0)),
        19 => c.set_line_cap([LineCap::Butt, LineCap::Round, LineCap::Square][(a[0] as usize).min(2)]),
        20 => c.set_line_join([LineJoin::Miter, LineJoin::Round, LineJoin::Bevel][(a[0] as usize).min(2)]),
        21 => c.set_alpha(f(0)),
        22 => c.set_composite(canvas::CompositeOp::parse(string(a[0]))),
        23 => c.set_shadow_color(color()),
        24 => c.set_shadow_blur(f(0)),
        25 => c.set_shadow_offset(f(0), f(1)),
        26 => drop(c.set_font(string(a[0]))),
        27 => c.set_text_align(string(a[0])),
        28 => c.set_text_baseline(string(a[0])),
        29 => {
            match a[0] as u64 {
                0 => c.fill_rule(a[1] != 0.0),
                id => drop(c.fill_with(paths, id, a[1] != 0.0)),
            }
            return true;
        }
        30 => {
            match a[0] as u64 {
                0 => c.stroke(),
                id => drop(c.stroke_with(paths, id)),
            }
            return true;
        }
        31 => match a[0] as u64 {
            0 => c.clip_rule(a[1] != 0.0),
            id => drop(c.clip_with(paths, id, a[1] != 0.0)),
        },
        32..=34 if finite => {
            match op {
                32 => c.fill_rect(f(0), f(1), f(2), f(3)),
                33 => c.stroke_rect(f(0), f(1), f(2), f(3)),
                _ => c.clear_rect(f(0), f(1), f(2), f(3)),
            }
            return true;
        }
        _ => {}
    }
    false
}

/// `drawImage` from a canvas in the same document. Source rectangles outside the canvas paint
/// nothing (documented subset behaviour).
fn draw_canvas(host: &DomHost, n: u32, src: u32, (from, to): ([f32; 4], [f32; 4])) -> Result<(), String> {
    with(host, n, |_| {})?;
    let e = host.engine.borrow();
    let Some((w, h)) = e.canvases.read_canvas(src, |c| c.map(|c| c.size())) else { return Ok(()) };
    if in_source(from, w, h) {
        e.canvases.draw_canvas(src, n, from, to);
    }
    Ok(())
}

/// `drawImage` from a decoded image; one that has not loaded paints nothing.
fn draw_url(host: &DomHost, n: u32, url: &str, (from, to): ([f32; 4], [f32; 4])) -> Result<(), String> {
    let entry = host.engine.borrow().image_pixels(url);
    let Some(e) = entry.filter(|e| in_source(from, e.width, e.height)) else { return Ok(()) };
    with(host, n, |c| c.draw_image(&e.rgba, (e.width, e.height), Some(e.id as u64), from, to))
}

fn in_source(r: [f32; 4], w: u32, h: u32) -> bool {
    r[2] > 0.0 && r[3] > 0.0 && r[0] >= 0.0 && r[1] >= 0.0 && r[0] + r[2] <= w as f32 && r[1] + r[3] <= h as f32
}

fn node(args: &[Val], i: usize) -> Result<u32, String> {
    args.get(i)
        .and_then(|v| v.as_f64())
        .map(|n| n as u32)
        .ok_or_else(|| format!("TypeError: canvas op argument {i} must be a node id"))
}

fn num(args: &[Val], i: usize) -> f32 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32
}

fn str_of(args: &[Val], i: usize) -> &str {
    args.get(i).and_then(|v| v.as_str()).unwrap_or("")
}

/// Bitmap size from the `width`/`height` content attributes: defaults 300×150, negatives clamp to
/// 0, anything huge clamps to `MAX_CANVAS_DIM` (the attribute itself is untouched).
pub(crate) fn canvas_dims(e: &rendrix_core::Engine, n: u32) -> (u32, u32) {
    let dim = |name: &str, def: f64| {
        let v = e.doc.get_attr(n, name).and_then(|s| s.trim().parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(def);
        v.clamp(0.0, canvas::MAX_CANVAS_DIM as f64) as u32
    };
    (dim("width", 300.0), dim("height", 150.0))
}

/// Run `f` on an existing (reconciled) bitmap; missing canvas elements are an error. Attribute
/// changes via `setAttribute` resize here, which clears the bitmap per spec.
fn with<R>(host: &DomHost, n: u32, f: impl FnOnce(&mut Canvas2D) -> R) -> Result<R, String> {
    let e = host.engine.borrow();
    if !e.doc.is_alive(n) || e.doc.tag(n) != Some("canvas") {
        return Err("InvalidStateError: canvas element is not in the document".to_string());
    }
    let (w, h) = canvas_dims(&e, n);
    Ok(e.canvases.with_canvas(n, w, h, f))
}

/// Invalidation for a canvas draw: only the canvas element is marked (pending set), plus the
/// global `paint` flag so `Engine::update` repaints **without** restyle or relayout.
fn touch(host: &DomHost, n: u32) {
    let mut engine = host.engine.borrow_mut();
    engine.canvases.mark_dirty(n);
    engine.doc.dirty.paint = true;
}

fn gradient_of(json: &str) -> Result<Paint, String> {
    let g: serde_json::Value = serde_json::from_str(json).map_err(|_| "SyntaxError: invalid paint style".to_string())?;
    {
        let num = |k: &str| g.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        let mut stops: Vec<(f32, rendrix_css::Color)> = Vec::new();
        for s in g
            .get("stops")
            .and_then(|s| s.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let off = s
                .get(0)
                .and_then(|x| x.as_f64())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0) as f32;
            let col = s.get(1).and_then(|x| x.as_str()).unwrap_or("");
            let col = canvas::parse_color(col)
                .ok_or_else(|| format!("SyntaxError: unsupported gradient color '{col}'"))?;
            stops.push((off, col));
        }
        if stops.is_empty() {
            return Err("SyntaxError: gradient needs at least one color stop".to_string());
        }
        stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let finite = |k: &str| {
            let f = num(k);
            f.is_finite()
                .then_some(f)
                .ok_or_else(|| format!("SyntaxError: gradient '{k}' must be finite"))
        };
        match g.get("type").and_then(|t| t.as_str()).unwrap_or("linear") {
            "radial" => {
                let (r0, r1) = (num("r0"), num("r1"));
                if r0 < 0.0 || r1 < 0.0 {
                    return Err("IndexSizeError: radial gradient radius must be non-negative".to_string());
                }
                for k in ["x0", "y0", "r0", "x1", "y1", "r1"] {
                    finite(k)?;
                }
                return Ok(Paint::Radial(rendrix_gfx::canvas::RadialGradient {
                    x0: num("x0"),
                    y0: num("y0"),
                    r0,
                    x1: num("x1"),
                    y1: num("y1"),
                    r1,
                    stops,
                }));
            }
            "conic" => {
                for k in ["x", "y", "start"] {
                    finite(k)?;
                }
                return Ok(Paint::Conic(rendrix_gfx::canvas::ConicGradient {
                    x: num("x"),
                    y: num("y"),
                    start: num("start"),
                    stops,
                }));
            }
            _ => {
                return Ok(Paint::Linear(LinearGradient {
                    x0: num("x0"),
                    y0: num("y0"),
                    x1: num("x1"),
                    y1: num("y1"),
                    stops,
                }));
            }
        }
    }
}

/// Build single-line inline content for canvas text, shaped through the shared `TextSystem`
/// (same fonts, same shaping as DOM text — no canvas-only font stack).
fn text_content_for(font: &CanvasFont, text: &str) -> rendrix_layout::InlineContent {
    use rendrix_css::{ComputedStyle, FontStyle, WhiteSpace};
    use rendrix_layout::{InlineContent, InlineRun};
    let mut s = ComputedStyle::default();
    s.font_size = font.size;
    s.font_family = font.families.clone().into();
    s.font_weight = font.weight;
    s.font_style = if font.italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    s.white_space = WhiteSpace::NoWrap;
    let s = Arc::new(s);
    InlineContent::new(
        vec![InlineRun {
            text: text.to_string(),
            style: s.clone(),
            node: 0,
            is_break: false,
        }],
        s,
    )
}

/// Ascent (baseline from paragraph top) and descent from a shaped paragraph.
fn text_ascent_descent(p: &Paragraph, size: f32) -> (f32, f32) {
    match p.glyphs.first() {
        Some(g) => (g.line_y, (p.height - g.line_y).max(0.0)),
        None => (size * 0.8, size * 0.2),
    }
}

/// `measureText`: JSON `{w, a, d}` (advance, ascent, descent in user units).
fn measure_text(host: &DomHost, n: u32, text: &str) -> Result<String, String> {
    let font = with(host, n, |c| c.font())?;
    let content = text_content_for(&font, text);
    let e = host.engine.borrow();
    let mut t = e.text_borrow();
    let p = t.paragraph(&content, None);
    let (a, d) = text_ascent_descent(&p, font.size);
    Ok(format!("{{\"w\":{},\"a\":{},\"d\":{}}}", p.width, a, d))
}

/// `fillText`/`strokeText` (`is_stroke` selects the stroke style). Shaped through the shared
/// `TextSystem`; glyphs are axis-aligned in device space (rotation/skew of the CTM moves the
/// origin but does not rotate glyph bitmaps — documented approximation). Non-finite
/// positions or `maxWidth <= 0` paint nothing.
#[allow(clippy::too_many_arguments)]
fn fill_text(
    host: &DomHost,
    n: u32,
    text: &str,
    x: f32,
    y: f32,
    max_w: Option<f32>,
    is_stroke: bool,
) -> Result<(), String> {
    if !x.is_finite() || !y.is_finite() {
        return Ok(());
    }
    if let Some(m) = max_w {
        if !m.is_finite() || m <= 0.0 {
            return Ok(());
        }
    }
    if text.is_empty() {
        return Ok(());
    }
    let (font, align, baseline, xf, paint, alpha, gpu, pixels) = with(host, n, |c| {
        let p = if is_stroke {
            c.stroke_paint()
        } else {
            c.fill_paint()
        };
        (
            c.font(),
            c.text_align(),
            c.text_baseline(),
            c.ctm(),
            p,
            c.global_alpha(),
            c.gpu(),
            c.needs_glyph_pixels(),
        )
    })?;
    let det = (xf[0] * xf[3] - xf[1] * xf[2]).abs();
    if det < 1e-12 {
        return Ok(()); // singular CTM paints nothing, like the geometry path
    }
    let content = text_content_for(&font, text);
    let placed: Vec<PlacedGlyph> = {
        let e = host.engine.borrow();
        let mut t = e.text_borrow();
        let p = t.paragraph(&content, None);
        let w = p.width;
        let mw_scale = match max_w {
            Some(m) if w > 0.0 && m < w => m / w,
            _ => 1.0,
        };
        let sc = det.sqrt() * mw_scale;
        // Alignment in user units (scaled by maxWidth compression).
        let w_user = w * mw_scale;
        let ax = match align {
            CanvasTextAlign::Start | CanvasTextAlign::Left => x,
            CanvasTextAlign::End | CanvasTextAlign::Right => x - w_user,
            CanvasTextAlign::Center => x - w_user / 2.0,
        };
        // Baseline: paragraph top in user units.
        let (asc, desc) = text_ascent_descent(&p, font.size);
        let (asc_u, h_u, desc_u) = (asc * mw_scale, p.height * mw_scale, desc * mw_scale);
        let top = match baseline {
            CanvasTextBaseline::Alphabetic => y - asc_u,
            CanvasTextBaseline::Top => y,
            CanvasTextBaseline::Hanging => y - asc_u * 0.8,
            CanvasTextBaseline::Middle => y - h_u / 2.0,
            CanvasTextBaseline::Ideographic => y - asc_u - desc_u * 0.5,
            CanvasTextBaseline::Bottom => y - h_u,
        };
        // Device-space paragraph origin, anchored at the *baseline* (like the DOM text
        // path: bitmap top = baseline device pos + phys offset − bearing). The CTM may
        // rotate the origin; glyphs themselves stay axis-aligned (documented approximation).
        let base = top + asc_u;
        let dx0 = (xf[0] * ax + xf[2] * base + xf[4]).round() as i32;
        let dy0 = (xf[1] * ax + xf[3] * base + xf[5]).round() as i32;
        let mut out = Vec::with_capacity(p.glyphs.len());
        for g in &p.glyphs {
            let phys = g.glyph.physical((0.0, 0.0), sc.max(1e-3));
            let slot = gpu.as_ref().and_then(|g| g.borrow_mut().glyph(phys.cache_key, || t.raster(phys.cache_key)));
            let raster = if pixels { t.raster(phys.cache_key).filter(|r| r.width > 0 && r.height > 0) } else { None };
            let (w, h, left, top, is_color) = match (&slot, &raster) {
                (Some(s), _) => (s.w, s.h, s.left, s.top, s.is_color),
                (_, Some(r)) => (r.width, r.height, r.left, r.top, r.is_color),
                _ => continue, // blank glyphs (spaces)
            };
            let rgba = raster.map(|r| r.rgba).unwrap_or_default();
            out.push(PlacedGlyph { dx: dx0 + phys.x + left, dy: dy0 + phys.y - top, w, h, rgba, is_color, slot });
        }
        out
    };
    if placed.is_empty() {
        return Ok(());
    }
    with(host, n, |c| c.draw_glyphs(&placed, &paint, alpha))?;
    Ok(())
}

pub use rendrix_gfx::canvas::CanvasUpload;

/// Everything an engine changed since the last frame that its renderer has to know: retired and
/// decoded images, video frames, and canvases.
pub struct Uploads {
    retired: Vec<rendrix_gfx::ImageId>,
    images: Vec<rendrix_core::ImageEntry>,
    videos: Vec<rendrix_core::VideoFrameUpload>,
    canvases: Vec<CanvasUpload>,
}

pub fn take_uploads(engine: &rendrix_core::Engine) -> Uploads {
    Uploads { retired: engine.take_retired_images(), images: engine.take_image_uploads(), videos: engine.take_video_uploads(), canvases: take_canvas_uploads(engine) }
}

impl Uploads {
    /// Hand it over. Accelerated canvases are bound, not uploaded.
    pub fn apply(self, renderer: &mut rendrix_gfx::Renderer) {
        for id in self.retired {
            renderer.free_image(id);
        }
        for img in self.images {
            renderer.upload_image_as(img.id, &img.rgba, img.width, img.height);
        }
        for frame in self.videos {
            renderer.upload_video(frame.node, &frame.rgba, frame.width, frame.height);
        }
        for up in self.canvases {
            if let Some(view) = &up.view {
                renderer.bind_canvas(up.node, view, up.width, up.height, up.opaque);
            } else if up.rgba.is_empty() {
                renderer.remove_canvas(up.node);
            } else {
                match up.dirty {
                    Some(r) if r[2] * r[3] * 2 < up.width * up.height => renderer.update_canvas_region(up.node, &up.rgba, up.width, up.height, r),
                    _ => renderer.upload_canvas(up.node, &up.rgba, up.width, up.height),
                }
            }
        }
    }
}

/// [`take_uploads`] straight into a renderer.
pub fn flush_uploads(engine: &rendrix_core::Engine, renderer: &mut rendrix_gfx::Renderer) {
    take_uploads(engine).apply(renderer);
}

pub fn take_canvas_uploads(engine: &rendrix_core::Engine) -> Vec<CanvasUpload> {
    if !engine.doc.has_canvas {
        return Vec::new();
    }
    crate::scene3d::flush_scenes(engine);
    // Reconcile attribute sizes first (a `setAttribute('width',…)` without a JS setter call
    // still resizes + clears the bitmap, per spec). A size change marks the whole bitmap so
    // the recreated GPU target is refreshed even with no further draws.
    for (n, w, h) in doc_canvases(engine).filter(|c| !engine.canvases.is_external(c.0)) {
        let changed = engine.canvases.read_canvas(n, |c| {
            c.map(|c| c.size() != (w, h)).unwrap_or(w != 0 && h != 0)
        });
        engine.canvases.with_canvas(n, w, h, |_| {});
        if changed {
            engine.canvases.with_canvas(n, w, h, |c| c.mark_full());
        }
    }
    engine.canvases.take_uploads()
}

fn doc_canvases(engine: &rendrix_core::Engine) -> impl Iterator<Item=(u32, u32, u32)> + '_ {
    let root = engine.doc.root();
    engine
        .doc
        .walk(root)
        .filter(move |n| engine.doc.tag(*n) == Some("canvas"))
        .map(move |n| {
            let (w, h) = canvas_dims(engine, n);
            (n, w, h)
        })
}
