//! Painting: layout boxes → display list, plus the hit-test list built in the same traversal.

use crate::boxtree::ANON;
use crate::Engine;
use rendrix_css::animation::{mat4_backfacing, mat4_flatten, mat4_homography, mat4_is_affine_2d, mat4_mul, mat4_perspective, mat4_translate, mat_apply, mat_invert, mat_mul, transform_matrix, transform_matrix4, Mat4, Matrix, IDENTITY, IDENTITY4};
use rendrix_css::{BackgroundClip, BackgroundImage, BackgroundRepeat, BackgroundSize, BorderStyle, RadialSize, ClipPath, Color, ComputedStyle, Dim, ObjectFit, Overflow, PointerEvents, Position, Visibility, WhiteSpace};
use rendrix_dom::NodeId;
use rendrix_gfx::{canvas_image_id, Border, DisplayList, Fill, Gradient, GradientShape, ImageItem, Item, LayerInfo, MaskInfo, RectItem, Scene3DItem, ShadowItem, TextItem};
use rendrix_layout::{BoxLayout, InlineContent, InlineRun, LayoutKind, LayoutNode, LayoutResult};
use std::sync::Arc;

/// Place a replaced element's picture inside its content box, honouring `object-fit`.
/// `<img>` and `<video>` both paint through this, so they cannot drift apart.
fn replaced_quad(image: u32, iw: f32, ih: f32, content: [f32; 4], radii: [f32; 4], style: &ComputedStyle) -> Option<Item> {
    let [content_x, content_y, dw, dh] = content;
    if iw <= 0.0 || ih <= 0.0 || dw <= 0.0 || dh <= 0.0 {
        return None;
    }
    // The picture's drawn size, then `object-position` places it (percentages of the free
    // space, so 50% centres), and the part outside the content box is cut off through UVs.
    let (w, h) = match style.object_fit {
        ObjectFit::Fill => (dw, dh),
        ObjectFit::Contain | ObjectFit::ScaleDown => {
            let mut k = (dw / iw).min(dh / ih);
            if style.object_fit == ObjectFit::ScaleDown {
                k = k.min(1.0);
            }
            (iw * k, ih * k)
        }
        ObjectFit::None => (iw, ih),
        ObjectFit::Cover => {
            let k = (dw / iw).max(dh / ih);
            (iw * k, ih * k)
        }
    };
    let place = |d: Dim, free: f32| match d {
        Dim::Px(p) => p,
        Dim::Percent(p) => free * p / 100.0,
        Dim::Calc(p, px) => free * p / 100.0 + px,
        _ => free / 2.0,
    };
    let (x, y) = (content_x + place(style.object_position.0, dw - w), content_y + place(style.object_position.1, dh - h));
    let (x0, y0) = (x.max(content_x), y.max(content_y));
    let (x1, y1) = ((x + w).min(content_x + dw), (y + h).min(content_y + dh));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let r = [x0, y0, x1 - x0, y1 - y0];
    let uv = [(x0 - x) / w, (y0 - y) / h, (x1 - x0) / w, (y1 - y0) / h];
    Some(Item::Image(ImageItem { image, rect: r, radii, uv }))
}

#[derive(Debug, Clone)]
pub struct HitEntry {
    pub node: NodeId,
    /// Rectangle in the local (pre-transform) coordinate space of this entry.
    pub rect: [f32; 4],
    /// Inverse of the cumulative transform, `None` for identity.
    pub inv: Option<Matrix>,
    /// Axis-aligned clip in viewport space.
    pub clip: [f32; 4],
    pub pointer_events: bool,
}

/// Scroll geometry of one scroll container, used to clamp and to hit-test wheel events.
#[derive(Debug, Clone, Copy)]
pub struct ScrollInfo {
    pub node: NodeId,
    pub rect: [f32; 4],
    pub clip: [f32; 4],
    pub max_x: f32,
    pub max_y: f32,
}

pub(crate) struct Painter<'a> {
    pub engine: &'a Engine,
    pub res: &'a LayoutResult,
    pub list: DisplayList,
    pub hits: Vec<HitEntry>,
    pub scrolls: Vec<ScrollInfo>,
    xf: Vec<Matrix>,
    clips: Vec<[f32; 4]>,
    skip_body_bg: Option<NodeId>,
    root: NodeId,
    /// Painting the glyph mask for `background-clip: text`: text shadows are left out.
    text_mask: bool,
    /// The 3D context the next children paint in, in the coordinates they are emitted in:
    /// the parent's `perspective`, and the accumulated matrix of a `preserve-3d` parent.
    ctx3d: Vec<Option<Mat4>>,
    /// Elements with a `view-transition-name` and the display items each painted.
    pub vt_ranges: Vec<crate::viewtx::NamedRange>,
    /// Motion shown by the items painted so far.
    pub motions: Vec<crate::motion::Motion>,
}

fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].max(b[0]), a[1].max(b[1]));
    let (x1, y1) = ((a[0] + a[2]).min(b[0] + b[2]), (a[1] + a[3]).min(b[1] + b[3]));
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

fn aabb(m: Matrix, r: [f32; 4]) -> [f32; 4] {
    let cs = [mat_apply(m, r[0], r[1]), mat_apply(m, r[0] + r[2], r[1]), mat_apply(m, r[0], r[1] + r[3]), mat_apply(m, r[0] + r[2], r[1] + r[3])];
    let x0 = cs.iter().map(|c| c.0).fold(f32::MAX, f32::min);
    let x1 = cs.iter().map(|c| c.0).fold(f32::MIN, f32::max);
    let y0 = cs.iter().map(|c| c.1).fold(f32::MAX, f32::min);
    let y1 = cs.iter().map(|c| c.1).fold(f32::MIN, f32::max);
    [x0, y0, x1 - x0, y1 - y0]
}

fn resolve_radii(s: &ComputedStyle, w: f32, h: f32) -> [f32; 4] {
    let basis = w.min(h);
    let r = |d: Dim| match d {
        Dim::Px(v) => v,
        Dim::Percent(p) => p / 100.0 * basis,
        Dim::Calc(p, px) => p / 100.0 * basis + px,
        Dim::Clamp(..) | Dim::Blend(..) => d.resolve(basis).unwrap_or(0.0),
        // Paint has no resolved size for a content-based dimension; layout already turned it
        // into the box's geometry.
        Dim::Auto | Dim::FitContent => 0.0,
    };
    [r(s.border_radius[0]), r(s.border_radius[1]), r(s.border_radius[2]), r(s.border_radius[3])]
}

const ELLIPSIS: &str = "…";

/// Truncate single-line (`white-space: nowrap`) text with `text-overflow: ellipsis`
/// to `max_width`, appending `…`. Returns the original content when no truncation
/// is needed. Multi-run styling is preserved; only the first line (up to `<br>`) is kept.
fn ellipsize_content(content: &Arc<InlineContent>, max_width: f32, engine: &Engine) -> Arc<InlineContent> {
    if !content.container.text_overflow_ellipsis {
        return content.clone();
    }
    if !matches!(content.container.white_space, WhiteSpace::NoWrap) {
        return content.clone();
    }
    if !max_width.is_finite() || max_width <= 0.0 {
        let style = content.runs.first().map(|r| r.style.clone()).unwrap_or_else(|| content.container.clone());
        return Arc::new(InlineContent::new(
            vec![InlineRun { text: ELLIPSIS.to_string(), style, node: content.runs.first().map(|r| r.node).unwrap_or(0), is_break: false }],
            content.container.clone(),
        ));
    }
    // Only the first line participates (explicit breaks start new lines even with nowrap).
    let first_line: Vec<&InlineRun> = content.runs.iter().take_while(|r| !r.is_break).collect();
    if first_line.is_empty() {
        return content.clone();
    }
    let total_chars: usize = first_line.iter().map(|r| r.text.chars().count()).sum();
    if total_chars == 0 {
        return content.clone();
    }
    let natural = engine.text_borrow().paragraph(content, None).width;
    if natural <= max_width {
        return content.clone();
    }
    // Binary search the longest prefix whose width with `…` still fits.
    let mut lo = 0usize;
    let mut hi = total_chars;
    let mut best = 0usize;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let cand = truncate_runs(content, &first_line, mid);
        let w = engine.text_borrow().paragraph(&cand, None).width;
        if w <= max_width {
            best = mid;
            lo = mid + 1;
            if mid == total_chars {
                break;
            }
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    Arc::new(truncate_runs(content, &first_line, best))
}

/// Build truncated content keeping the first `keep` chars of `first_line` plus `…`.
fn truncate_runs(content: &Arc<InlineContent>, first_line: &[&InlineRun], keep: usize) -> InlineContent {
    if keep == 0 {
        let style = first_line.first().map(|r| r.style.clone()).unwrap_or_else(|| content.container.clone());
        let node = first_line.first().map(|r| r.node).unwrap_or(0);
        return InlineContent::new(
            vec![InlineRun { text: ELLIPSIS.to_string(), style, node, is_break: false }],
            content.container.clone(),
        );
    }
    let mut out: Vec<InlineRun> = Vec::new();
    let mut remaining = keep;
    for r in first_line {
        let n = r.text.chars().count();
        if remaining >= n {
            out.push((*r).clone());
            remaining -= n;
        } else {
            let prefix: String = r.text.chars().take(remaining).collect();
            out.push(InlineRun { text: format!("{prefix}{ELLIPSIS}"), style: r.style.clone(), node: r.node, is_break: false });
            return InlineContent::new(out, content.container.clone());
        }
    }
    // `keep` covered everything (only reachable when the full text + `…` still fits,
    // or as a rounding fallback): force the ellipsis so callers always see `…`.
    if let Some(last) = out.last_mut() {
        if !last.text.ends_with(ELLIPSIS) {
            last.text.push_str(ELLIPSIS);
        }
        InlineContent::new(out, content.container.clone())
    } else {
        InlineContent::new(out, content.container.clone())
    }
}

/// Apply `-webkit-line-clamp`: keep at most N shaped lines, appending `…` to the
/// last visible line. Content is rewritten (not filtered at draw time) so hit
/// regions and selection geometry stay consistent with what is painted.
fn clamp_content(content: &Arc<InlineContent>, max_width: f32, engine: &Engine) -> Arc<InlineContent> {
    let max_lines = match content.container.line_clamp {
        Some(n) if n > 0 => n as usize,
        _ => return content.clone(),
    };
    if !max_width.is_finite() || max_width <= 0.0 {
        return content.clone();
    }
    let total_chars: usize = content.runs.iter().map(|r| r.text.chars().count()).sum();
    if total_chars == 0 {
        return content.clone();
    }
    // Shaping at `max_width` gives one baseline y per visual line; counting distinct
    // baselines is a reliable proxy for the number of wrapped lines.
    fn lines(p: &rendrix_gfx::text::Paragraph) -> usize {
        p.glyphs.iter().map(|g| g.line_y.to_bits()).collect::<std::collections::HashSet<_>>().len()
    }
    let natural = engine.text_borrow().paragraph(content, Some(max_width));
    if lines(&natural) <= max_lines {
        return content.clone();
    }
    let all: Vec<&InlineRun> = content.runs.iter().collect();
    let mut lo = 0usize;
    let mut hi = total_chars;
    let mut best = 0usize;
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let cand = truncate_runs(content, &all, mid);
        let n = lines(&engine.text_borrow().paragraph(&cand, Some(max_width)));
        if n <= max_lines {
            best = mid;
            lo = mid + 1;
            if mid == total_chars {
                break;
            }
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    Arc::new(truncate_runs(content, &all, best))
}

impl<'a> Painter<'a> {
    pub fn new(engine: &'a Engine, res: &'a LayoutResult, list: DisplayList, root: NodeId) -> Self {
        let (list_w, list_h) = (list.width, list.height);
        Painter { engine, res, list, hits: Vec::new(), scrolls: Vec::new(), xf: vec![IDENTITY], clips: vec![[0.0, 0.0, list_w, list_h]], skip_body_bg: None, root, text_mask: false, ctx3d: vec![None], vt_ranges: Vec::new(), motions: Vec::new() }
    }

    /// Paint the constraint-validation bubble: a soft-shadowed rounded surface in the app's own
    /// palette, with the browser-ish message of the constraint that failed. It is drawn after the
    /// document so no app content can cover it, and never as an OS dialog.
    pub(crate) fn push_validation_bubble(&mut self, rect: [f32; 4], content: &rendrix_layout::InlineContent, colors: (Color, Color)) {
        let (surface, ink) = colors;
        let radii = [6.0; 4];
        self.list.push(Item::Shadow(ShadowItem {
            rect,
            radii,
            blur: 10.0,
            color: Color { a: 0.30, ..Color::BLACK },
            inset: false,
            hole: rect,
        }));
        self.list.push(Item::Rect(RectItem { rect, radii, fill: Fill::Solid(surface), border: Some(Border::solid([1.0; 4], Color { a: 0.12, ..ink })) }));
        self.list.push(Item::Text(TextItem { content: std::sync::Arc::new(content.clone()), x: rect[0] + 12.0, y: rect[1] + 9.0, width: rect[2] - 24.0 }));
    }

    pub fn set_skip_body_background(&mut self, body: Option<NodeId>) {
        self.skip_body_bg = body;
    }

    fn cur_xf(&self) -> Matrix {
        *self.xf.last().unwrap()
    }

    fn cur_clip(&self) -> [f32; 4] {
        *self.clips.last().unwrap()
    }

    fn add_hit(&mut self, node: NodeId, rect: [f32; 4], style: &ComputedStyle) {
        let m = self.cur_xf();
        let inv = if m == IDENTITY { None } else { mat_invert(m) };
        self.hits.push(HitEntry { node, rect, inv, clip: self.cur_clip(), pointer_events: style.pointer_events != PointerEvents::None });
    }

    fn color_visible(c: Color) -> bool {
        c.a > 0.0
    }

    /// `position: sticky` as relative clamped inside the nearest scrollport.
    /// Falls back to the relative position when there is no scrollable ancestor
    /// (or the insets are all `auto`). Release within the containing block is not
    /// modelled: the box sticks to the scrollport while any of it would show.
    fn sticky_rect(&self, id: u64, style: &ComputedStyle, rect: [f32; 4]) -> [f32; 4] {
        if style.position != Position::Sticky {
            return rect;
        }
        let mut anc = self.engine.doc.parent(id as NodeId);
        let mut port: Option<ScrollInfo> = None;
        while let Some(a) = anc {
            if let Some(s) = self.scrolls.iter().find(|s| s.node == a) {
                port = Some(*s);
                break;
            }
            anc = self.engine.doc.parent(a);
        }
        let Some(p) = port else { return rect };
        if p.rect[2] <= 0.0 || p.rect[3] <= 0.0 {
            return rect;
        }
        let has = |d: Dim| !matches!(d, Dim::Auto);
        let res = |d: Dim, basis: f32| d.resolve(basis).unwrap_or(0.0);
        let (mut x, mut y) = (rect[0], rect[1]);
        let top = has(style.inset[0]).then(|| p.rect[1] + res(style.inset[0], p.rect[3]));
        let bottom = has(style.inset[2]).then(|| p.rect[1] + p.rect[3] - rect[3] - res(style.inset[2], p.rect[3]));
        match (top, bottom) {
            (Some(t), Some(b)) if b >= t => y = y.clamp(t, b),
            (Some(t), _) => y = y.max(t),
            (None, Some(b)) => y = y.min(b),
            (None, None) => {}
        }
        let left = has(style.inset[3]).then(|| p.rect[0] + res(style.inset[3], p.rect[2]));
        let right = has(style.inset[1]).then(|| p.rect[0] + p.rect[2] - rect[2] - res(style.inset[1], p.rect[2]));
        match (left, right) {
            (Some(l), Some(r)) if r >= l => x = x.clamp(l, r),
            (Some(l), _) => x = x.max(l),
            (None, Some(r)) => x = x.min(r),
            (None, None) => {}
        }
        [x, y, rect[2], rect[3]]
    }

    /// Emit `clip-path` for a visible box. Returns true when a GPU clip was pushed
    /// (the caller pops both the GPU item and the CPU cull/hit clip).
    fn push_clip_path(&mut self, style: &ComputedStyle, rect: [f32; 4]) -> bool {
        use rendrix_css::ClipPath as CP;
        let (w, h) = (rect[2], rect[3]);
        let res = |d: Dim, basis: f32| d.resolve(basis).unwrap_or(0.0);
        // (gpu clip rect, ellipse?).
        let (clip_rect, ellipse): ([f32; 4], bool) = match &style.clip_path {
            CP::None => return false,
            CP::Inset { top, right, bottom, left } => {
                let (t, r, b, l) = (res(*top, h), res(*right, w), res(*bottom, h), res(*left, w));
                ([rect[0] + l, rect[1] + t, (w - l - r).max(0.0), (h - t - b).max(0.0)], false)
            }
            CP::Circle { r, cx, cy } => {
                let diag = (w * w + h * h).sqrt() / std::f32::consts::SQRT_2;
                let (rr, ccx, ccy) = (res(*r, diag).max(0.0), res(*cx, w), res(*cy, h));
                ([rect[0] + ccx - rr, rect[1] + ccy - rr, 2.0 * rr, 2.0 * rr], true)
            }
            CP::Ellipse { rx, ry, cx, cy } => {
                let (rrx, rry) = (res(*rx, w).max(0.0), res(*ry, h).max(0.0));
                let (ccx, ccy) = (res(*cx, w), res(*cy, h));
                ([rect[0] + ccx - rrx, rect[1] + ccy - rry, 2.0 * rrx, 2.0 * rry], true)
            }
            CP::Polygon(pts) => {
                // Per-pixel polygon clipping needs an offscreen pass: cull to the
                // bounding box (documented gap).
                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                for (px, py) in pts {
                    x0 = x0.min(res(*px, w));
                    y0 = y0.min(res(*py, h));
                    x1 = x1.max(res(*px, w));
                    y1 = y1.max(res(*py, h));
                }
                ([rect[0] + x0, rect[1] + y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)], false)
            }
        };
        if ellipse {
            self.list.push(Item::PushEllipseClip { rect: clip_rect });
        } else {
            self.list.push(Item::PushClip { rect: clip_rect, radius: 0.0 });
        }
        let c = intersect(self.cur_clip(), aabb(self.cur_xf(), clip_rect));
        self.clips.push(c);
        true
    }

    pub fn paint_root(&mut self, node: &LayoutNode) {
        self.paint_node(node, (0.0, 0.0), (self.list.width, self.list.height));
    }

    fn paint_node(&mut self, node: &LayoutNode, origin: (f32, f32), containing: (f32, f32)) {
        let Some(b) = self.res.boxes.get(&node.id).copied() else { return };
        let mut style = node.style.clone();
        if let Some(path) = &style.offset_path {
            let (px, py, tangent) = path.sample_in(style.offset_distance, containing, (b.width, b.height));
            let (follow, angle) = style.offset_rotate;
            let ox = style.transform_origin.0.resolve(b.width).unwrap_or_default();
            let oy = style.transform_origin.1.resolve(b.height).unwrap_or_default();
            // Apply motion after individual transforms and before the transform list.
            let s = Arc::make_mut(&mut style);
            s.transform.splice(0..0, [
                rendrix_css::TransformOp::Translate(Dim::Px(px - b.x - ox), Dim::Px(py - b.y - oy)),
                rendrix_css::TransformOp::Rotate(angle + if follow { tangent } else { 0.0 }),
            ]);
        }
        let (x, y) = (origin.0 + b.x, origin.1 + b.y);
        // `position: sticky` behaves as relative clamped inside the nearest scrollport.
        let rect = self.sticky_rect(node.id, &style, [x, y, b.width, b.height]);
        let is_real = node.id & ANON == 0;
        let ctx3d = self.ctx3d.last().copied().flatten();
        let three_d = ctx3d.is_some() || style.full_transform().iter().any(|o| o.is_3d());

        // Cull boxes whose whole footprint (including scrollable overflow, shadows and outlines) is
        // outside the current clip: nothing below them can be visible or hit.
        if node.id != self.root as u64 {
            let reach = style.box_shadow.iter().map(|s| s.blur + s.spread.abs() + s.dx.abs().max(s.dy.abs())).fold(0.0f32, f32::max) + style.outline_width + style.outline_offset.abs() + 2.0 + self.engine.effect(node.id as NodeId).map_or(0.0, |e| e.margin);
            let (ew, eh) = (b.width.max(b.content_width + b.border[3]), b.height.max(b.content_height + b.border[0]));
            let ext = [rect[0] - reach, rect[1] - reach, ew + 2.0 * reach, eh + 2.0 * reach];
            let screen = aabb(self.cur_xf(), if style.has_transform() { transformed_bounds(&style, ext, rect) } else { ext });
            let clip = self.cur_clip();
            if !three_d && (screen[0] >= clip[0] + clip[2] || screen[1] >= clip[1] + clip[3] || screen[0] + screen[2] <= clip[0] || screen[1] + screen[3] <= clip[1]) {
                return;
            }
        }

        let mut pops: Vec<Item> = Vec::new();
        let mut popped_xf = false;
        // View transitions: remember what this named element paints, and ease it from its old
        // box while a transition runs.
        let vt_name = style.view_transition_name.as_ref().filter(|_| is_real).map(|n| if n == "auto" { format!("auto-{}", node.id) } else { n.clone() });
        let vt_start = self.list.items.len();
        let mut vt_xf = false;
        if let Some(m) = vt_name.as_deref().and_then(|n| self.engine.view_transition_transform(n, rect)) {
            if m != IDENTITY {
                self.list.push(Item::PushTransform(m));
                let cum = mat_mul(self.cur_xf(), m);
                self.xf.push(cum);
                vt_xf = true;
            }
        }
        let mut popped_3d_clip = false;
        // Flattening properties turn a `preserve-3d` box back into a flat group.
        let preserve = style.transform_style == rendrix_css::TransformStyle::Preserve3d
            && style.opacity >= 1.0
            && style.filter.is_empty()
            && style.backdrop_filter.is_empty()
            && style.mask_image.is_none()
            && style.mask_gradient.is_none()
            && matches!(style.clip_path, ClipPath::None)
            && style.mix_blend_mode == rendrix_css::BlendMode::Normal
            && !style.isolation
            && !style.clips_overflow();
        // The full matrix of this box in the coordinates it is emitted in.
        let mut f3 = IDENTITY4;
        // Motion a presenter can continue needs its transform and its layer in the list even
        // while they do nothing.
        let mut moving = if self.engine.record_motion && is_real && !three_d && style.offset_path.is_none() { self.engine.moving(node.id as NodeId) } else { None };
        if let Some(m) = &mut moving {
            m.motion.rect = [x, y, b.width, b.height];
        }
        if three_d {
            if style.has_transform() {
                let own = transform_matrix4(&style.full_transform(), style.transform_origin, b.width, b.height);
                f3 = mat4_mul(&mat4_mul(&mat4_translate(x, y, 0.0), &own), &mat4_translate(-x, -y, 0.0));
            }
            if let Some(c) = ctx3d {
                f3 = mat4_mul(&c, &f3);
            }
            if style.backface_visibility == rendrix_css::BackfaceVisibility::Hidden && mat4_backfacing(&f3) {
                return;
            }
            let flat = mat4_flatten(&f3);
            if mat4_is_affine_2d(&f3) {
                if flat != IDENTITY {
                    self.list.push(Item::PushTransform(flat));
                    pops.push(Item::PopTransform);
                }
            } else {
                // A real perspective divide: draw the box flat into a layer covering what it
                // paints (overflow, shadows, outline included) and composite it projected.
                let reach = style.box_shadow.iter().map(|s| s.blur + s.spread.abs() + s.dx.abs().max(s.dy.abs())).fold(0.0f32, f32::max) + style.outline_width + style.outline_offset.abs() + 2.0;
                let (ew, eh) = (b.width.max(b.content_width + b.border[3]), b.height.max(b.content_height + b.border[0]));
                let ext = [x - reach, y - reach, ew + 2.0 * reach, eh + 2.0 * reach];
                self.list.push(Item::PushLayer(LayerInfo { rect: ext, opacity: 1.0, projection: Some(mat4_homography(&f3)), ..Default::default() }));
                pops.push(Item::PopLayer);
                // Nothing inside is culled against the flat approximation.
                self.clips.push([-1.0e7, -1.0e7, 2.0e7, 2.0e7]);
                popped_3d_clip = true;
            }
            // Hit testing uses the orthographic flattening.
            let cum = mat_mul(self.cur_xf(), flat);
            self.xf.push(cum);
            popped_xf = true;
        } else if style.has_transform() || moving.as_ref().is_some_and(|m| m.transform) {
            let full = crate::motion::box_transform(&style, [x, y, b.width, b.height]);
            if let Some(m) = &mut moving {
                m.motion.transform = Some(self.list.items.len());
            }
            self.list.push(Item::PushTransform(full));
            let cum = mat_mul(self.cur_xf(), full);
            self.xf.push(cum);
            popped_xf = true;
            pops.push(Item::PopTransform);
        }
        // Effects that read pixels — or isolate a group — need a real offscreen layer.
        // Plain `opacity < 1` is one of them: children must blend with each other first,
        // then the whole group composites once at that opacity. A per-item `PushOpacity`
        // would instead blend every translucent sibling against the backdrop pairwise,
        // which is visibly wrong for overlapping content (see `LayerInfo::needs_pass`).
        let polygon: Option<Vec<[f32; 2]>> = match &style.clip_path {
            ClipPath::Polygon(pts) if !pts.is_empty() => {
                let res = |d: Dim, basis: f32| d.resolve(basis).unwrap_or(0.0);
                Some(pts.iter().map(|(px, py)| [res(*px, b.width), res(*py, b.height)]).collect())
            }
            _ => None,
        };
        // `mask-image`: the layer samples the image's alpha per pixel, so a spatially varying
        // mask stays exact instead of collapsing to one average alpha. An unresolved image
        // paints no mask.
        // Without its pixels a mask would let everything through, so this waits for them.
        let mask = style.mask_image.as_deref().and_then(|url| self.engine.image_pixels(url)).map(|img| MaskInfo {
            image: u64::from(img.id),
            // One tile placed by `mask-size`/`mask-position`. With both at their initial values the
            // image covers the border box (a single image tile cannot repeat).
            rect: if style.mask_size == BackgroundSize::Auto && style.mask_repeat == BackgroundRepeat::Repeat {
                [0.0, 0.0, b.width, b.height]
            } else {
                let (tw, th) = bg_tile_size(style.mask_size, [0.0, 0.0, b.width, b.height], Some((img.width as f32, img.height as f32)));
                [style.mask_position.0.resolve(b.width - tw).unwrap_or(0.0), style.mask_position.1.resolve(b.height - th).unwrap_or(0.0), tw, th]
            },
        });
        // A gradient `mask-image` is drawn, alpha inverted, into a `destination-out` layer over
        // the box's isolated group, just before that group closes.
        let mask_gradient = style.mask_gradient.as_ref().map(|g| self.mask_gradient_items(g, &style, rect));
        let effect = if is_real { self.engine.effect(node.id as NodeId).cloned() } else { None };
        if let Some(e) = &effect {
            e.tick(self.engine.now);
            if e.animate {
                self.engine.effect_running.set(true);
            }
        }
        let needs_layer = mask.is_some()
            || mask_gradient.is_some()
            || style.opacity < 1.0
            || !style.backdrop_filter.is_empty()
            || style.filter.iter().any(|o| !o.is_instance_foldable())
            || polygon.is_some()
            || style.mix_blend_mode != rendrix_css::BlendMode::Normal
            || style.isolation
            || effect.is_some()
            || moving.as_ref().is_some_and(|m| m.opacity);
        if needs_layer {
            if let Some(m) = &mut moving {
                m.motion.layer = Some(self.list.items.len());
            }
            self.list.push(Item::PushLayer(LayerInfo {
                blend: style.mix_blend_mode,
                isolate: style.isolation,
                rect,
                mask,
                radius: resolve_radii(&style, b.width, b.height)[0],
                opacity: style.opacity,
                filter: style.filter.clone(),
                backdrop: style.backdrop_filter.clone(),
                polygon: polygon.unwrap_or_default(),
                projection: None,
                effect,
            }));
            pops.push(Item::PopLayer);
            // Emitted (in reverse) just before the group's `PopLayer`.
            if let Some(items) = mask_gradient {
                pops.extend(items.into_iter().rev());
            }
        } else {
            // No group isolation needed: pointwise filter ops fold into each instance.
            // `opacity` is 1.0 here (anything lower took the layer branch) and
            // `backdrop-filter` is always handled by a layer, so neither needs a marker.
            if style.filter.iter().any(|o| !o.is_noop()) {
                self.list.push(Item::PushFilter(style.filter.clone()));
                pops.push(Item::PopFilter);
            }
        }
        self.motions.extend(moving.map(|m| m.motion));
        // `clip-path` clips the whole box (background included), so it wraps everything
        // below and pops before the markers above (pushed last, popped first).
        let mut pushed_clip_path = false;

        let visible = style.visibility == Visibility::Visible;
        if visible {
            pushed_clip_path = self.push_clip_path(&style, rect);
        }
        if visible {
            self.paint_self(node, &style, &b, rect);
            if style.background_clip.contains(&rendrix_css::BackgroundClip::Text) {
                self.paint_text_clipped_background(node, &style, &b, rect, origin);
            }
        }
        if is_real {
            self.add_hit(node.id as NodeId, rect, &style);
        }
        self.paint_content(node, &style, &b, rect, visible);
        // Children paint inside this box's perspective; a `preserve-3d` box also hands them
        // its own matrix and closes its flat drawing first, so each child projects itself.
        let persp = style.perspective.map(|d| {
            let po = (x + style.perspective_origin.0.resolve(b.width).unwrap_or(b.width / 2.0), y + style.perspective_origin.1.resolve(b.height).unwrap_or(b.height / 2.0));
            mat4_mul(&mat4_mul(&mat4_translate(po.0, po.1, 0.0), &mat4_perspective(d)), &mat4_translate(-po.0, -po.1, 0.0))
        });
        let child_ctx = if preserve {
            let base = if three_d { f3 } else if style.has_transform() {
                let own = transform_matrix4(&style.full_transform(), style.transform_origin, b.width, b.height);
                mat4_mul(&mat4_mul(&mat4_translate(x, y, 0.0), &own), &mat4_translate(-x, -y, 0.0))
            } else { IDENTITY4 };
            Some(persp.map_or(base, |p| mat4_mul(&base, &p)))
        } else {
            persp
        };
        if preserve && child_ctx.is_some_and(|m| m != IDENTITY4) {
            self.paint_decorations(node, &style, &b, rect, x, y, visible, is_real);
            for p in pops.drain(..).rev() {
                self.list.push(p);
            }
            if popped_3d_clip {
                self.clips.pop();
                popped_3d_clip = false;
            }
            if popped_xf {
                self.xf.pop();
                popped_xf = false;
            }
            self.ctx3d.push(child_ctx);
            self.paint_children(node, &style, &b, rect, origin);
            self.ctx3d.pop();
        } else {
            self.ctx3d.push(child_ctx);
            self.paint_children(node, &style, &b, rect, origin);
            self.ctx3d.pop();
            self.paint_decorations(node, &style, &b, rect, x, y, visible, is_real);
        }

        for p in pops.into_iter().rev() {
            self.list.push(p);
        }
        if pushed_clip_path {
            self.list.push(Item::PopClip);
            self.clips.pop();
        }
        if popped_3d_clip {
            self.clips.pop();
        }
        if popped_xf {
            self.xf.pop();
        }
        if vt_xf {
            self.list.push(Item::PopTransform);
            self.xf.pop();
        }
        if let Some(name) = vt_name {
            self.vt_ranges.push(crate::viewtx::NamedRange { name, rect, start: vt_start, end: self.list.items.len() });
        }
    }

    /// The `resize` grip and the outline, painted over the box's content.
    #[allow(clippy::too_many_arguments)]
    fn paint_decorations(&mut self, node: &LayoutNode, style: &ComputedStyle, b: &BoxLayout, rect: [f32; 4], x: f32, y: f32, visible: bool, is_real: bool) {
        let style = style.clone();
        let b = *b;
        // `resize` grip: three short diagonal rows of dots in the bottom-right corner.
        if visible && is_real && style.resize != rendrix_css::Resize::None && self.engine.resizable(node.id as NodeId).is_some() {
            let dark = style.color_scheme.is_dark(self.engine.dark);
            let ink = if dark { Color::rgba(1.0, 1.0, 1.0, 0.45) } else { Color::rgba(0.0, 0.0, 0.0, 0.4) };
            let (ex, ey) = (rect[0] + rect[2] - b.border[1] - 3.0, rect[1] + rect[3] - b.border[2] - 3.0);
            // A 3x3 grid, keeping the six dots on or below the anti-diagonal.
            for gx in 0..3 {
                for gy in 0..3 {
                    if gx + gy >= 2 {
                        let r = [ex - (2 - gx) as f32 * 3.5 - 1.5, ey - (2 - gy) as f32 * 3.5 - 1.5, 1.5, 1.5];
                        self.list.push(Item::Rect(RectItem { rect: r, radii: [0.75; 4], fill: Fill::Solid(ink), border: None }));
                    }
                }
            }
        }

        if visible && style.outline_width > 0.0 && !style.outline_color.is_transparent() && !matches!(style.outline_style, BorderStyle::None | BorderStyle::Hidden) {
            let o = style.outline_offset + style.outline_width / 2.0;
            let r = [x - o - style.outline_width / 2.0, y - o - style.outline_width / 2.0, b.width + 2.0 * o + style.outline_width, b.height + 2.0 * o + style.outline_width];
            let radii = resolve_radii(&style, b.width, b.height).map(|v| v + o + style.outline_width / 2.0);
            let s = [style.outline_style; 4];
            let border = Border { widths: [style.outline_width; 4], colors: shaded_border_colors(s, [style.outline_color; 4]), styles: s.map(border_style_code) };
            self.list.push(Item::Rect(RectItem { rect: r, radii, fill: Fill::None, border: Some(border) }));
        }
    }

    /// Items that cut a gradient `mask-image` out of the group below: a `destination-out`
    /// layer holding the gradient with its alpha inverted, tiled by `mask-size`,
    /// `mask-position` and `mask-repeat`. Area no tile covers is masked away.
    fn mask_gradient_items(&self, g: &BackgroundImage, style: &ComputedStyle, area: [f32; 4]) -> Vec<Item> {
        let invert = |stops: &[rendrix_css::GradientStop]| -> Vec<rendrix_css::GradientStop> {
            stops.iter().map(|s| rendrix_css::GradientStop { color: Color::rgba(0.0, 0.0, 0.0, 1.0 - s.color.a), ..s.clone() }).collect()
        };
        let inv = match g {
            BackgroundImage::LinearGradient { angle, stops, repeating, corner } => BackgroundImage::LinearGradient { angle: *angle, stops: invert(stops), repeating: *repeating, corner: *corner },
            BackgroundImage::RadialGradient { stops, circle, size, center, repeating } => BackgroundImage::RadialGradient { stops: invert(stops), circle: *circle, size: *size, center: *center, repeating: *repeating },
            BackgroundImage::ConicGradient { stops, from, center, repeating } => BackgroundImage::ConicGradient { stops: invert(stops), from: *from, center: *center, repeating: *repeating },
            BackgroundImage::Url(_) => return Vec::new(),
        };
        let mut out = vec![Item::PushLayer(LayerInfo { rect: area, opacity: 1.0, blend: rendrix_css::BlendMode::DestinationOut, ..Default::default() })];
        let (tw, th) = bg_tile_size(style.mask_size, area, None);
        let ox = area[0] + style.mask_position.0.resolve(area[2] - tw).unwrap_or(0.0);
        let oy = area[1] + style.mask_position.1.resolve(area[3] - th).unwrap_or(0.0);
        let (rx, ry) = match style.mask_repeat {
            BackgroundRepeat::Repeat => (true, true),
            BackgroundRepeat::RepeatX => (true, false),
            BackgroundRepeat::RepeatY => (false, true),
            _ => (false, false),
        };
        let starts = |o: f32, t: f32, a0: f32, alen: f32, rep: bool| -> Vec<f32> {
            if !rep || t < 0.5 {
                return vec![o];
            }
            let mut s = o - ((o - a0) / t).ceil() * t;
            let mut v = Vec::new();
            while s < a0 + alen && v.len() < 256 {
                v.push(s);
                s += t;
            }
            v
        };
        let (xs, ys) = (starts(ox, tw, area[0], area[2], rx), starts(oy, th, area[1], area[3], ry));
        let solid = |r: [f32; 4]| Item::Rect(RectItem { rect: r, radii: [0.0; 4], fill: Fill::Solid(Color::BLACK), border: None });
        for &ty in &ys {
            for &tx in &xs {
                if let Some(gr) = resolve_gradient(&inv, [tx, ty, tw, th]) {
                    out.push(Item::Rect(RectItem { rect: [tx, ty, tw, th], radii: [0.0; 4], fill: Fill::Gradient(gr), border: None }));
                }
            }
        }
        // Outside a non-repeating axis, nothing shows.
        let (x0, x1) = (xs.first().copied().unwrap_or(ox), xs.last().copied().unwrap_or(ox) + tw);
        let (y0, y1) = (ys.first().copied().unwrap_or(oy), ys.last().copied().unwrap_or(oy) + th);
        let (ax1, ay1) = (area[0] + area[2], area[1] + area[3]);
        if !ry {
            if y0 > area[1] {
                out.push(solid([area[0], area[1], area[2], y0 - area[1]]));
            }
            if y1 < ay1 {
                out.push(solid([area[0], y1, area[2], ay1 - y1]));
            }
        }
        if !rx {
            let (top, bot) = (y0.max(area[1]), y1.min(ay1));
            if x0 > area[0] && bot > top {
                out.push(solid([area[0], top, x0 - area[0], bot - top]));
            }
            if x1 < ax1 && bot > top {
                out.push(solid([x1, top, ax1 - x1, bot - top]));
            }
        }
        out.push(Item::PopLayer);
        out
    }

    fn paint_self(&mut self, node: &LayoutNode, style: &ComputedStyle, b: &BoxLayout, rect: [f32; 4]) {
        let id = node.id;
        let radii = resolve_radii(style, b.width, b.height);
        // Outer shadows, painted back-to-front.
        for sh in style.box_shadow.iter().rev().filter(|s| !s.inset) {
            if Self::color_visible(sh.color) {
                self.list.push(Item::Shadow(ShadowItem {
                    rect: [rect[0] + sh.dx - sh.spread, rect[1] + sh.dy - sh.spread, rect[2] + 2.0 * sh.spread, rect[3] + 2.0 * sh.spread],
                    radii: radii.map(|r| (r + sh.spread).max(0.0)),
                    blur: sh.blur,
                    color: sh.color,
                    inset: false,
                    hole: [0.0; 4],
                }));
            }
        }
        // Canvas background propagation: the root/body background is painted by the viewport.
        let propagated = id == self.root as u64 || Some(id as NodeId) == self.skip_body_bg;
        let has_border = style.border_width.iter().any(|w| *w > 0.0) && style.border_style.iter().any(|s| !matches!(s, BorderStyle::None | BorderStyle::Hidden));
        // A ready `border-image` replaces the border's styles (a failed one falls back to them).
        let border_image = self.border_image_ready(style);
        let border = if has_border && !border_image {
            Some(Border {
                widths: style.border_width,
                colors: shaded_border_colors(style.border_style, style.border_color),
                styles: style.border_style.map(border_style_code),
            })
        } else {
            None
        };
        let colour_clip = layer_of(&style.background_clip, style.background_images.len().max(1) - 1, BackgroundClip::BorderBox);
        if !propagated {
            let fill = if Self::color_visible(style.background_color) && colour_clip != BackgroundClip::Text { Fill::Solid(style.background_color) } else { Fill::None };
            if colour_clip == BackgroundClip::BorderBox || matches!(fill, Fill::None) {
                if !matches!(fill, Fill::None) || border.is_some() {
                    self.list.push(Item::Rect(RectItem { rect, radii, fill, border }));
                }
            } else {
                let (inner, inner_radii) = clip_box(colour_clip, style, rect, radii);
                self.list.push(Item::Rect(RectItem { rect: inner, radii: inner_radii, fill, border: None }));
                if border.is_some() {
                    self.list.push(Item::Rect(RectItem { rect, radii, fill: Fill::None, border }));
                }
            }
        } else if border.is_some() {
            self.list.push(Item::Rect(RectItem { rect, radii, fill: Fill::None, border }));
        }
        let (px, py, pw, ph) = (rect[0] + style.border_width[3], rect[1] + style.border_width[0], rect[2] - style.border_width[1] - style.border_width[3], rect[3] - style.border_width[0] - style.border_width[2]);
        // The canvas owns the colour of a propagated root/body background, but its image
        // layers still paint: over the whole canvas, so a page texture fills the viewport.
        let (area, img_radii) = if propagated {
            let canvas = self.clips[0];
            let x0 = px.min(canvas[0]);
            let y0 = py.min(canvas[1]);
            let x1 = (px + pw).max(canvas[0] + canvas[2]);
            let y1 = (py + ph).max(canvas[1] + canvas[3]);
            ([x0, y0, x1 - x0, y1 - y0], [0.0; 4])
        } else {
            ([px, py, pw, ph], radii)
        };
        // CSS paints the first layer on top, so draw the list back to front.
        // `background-blend-mode` blends each layer with the ones beneath it (and the colour)
        // inside an isolated group, so the element's backdrop is left out.
        let blending = style.background_blend_mode.iter().any(|m| *m != rendrix_css::BlendMode::Normal) && !style.background_images.is_empty();
        if blending {
            self.list.push(Item::PushLayer(LayerInfo { rect, opacity: 1.0, isolate: true, ..Default::default() }));
        }
        for (li, img) in style.background_images.iter().enumerate().rev() {
            let clip = layer_of(&style.background_clip, li, BackgroundClip::BorderBox);
            if clip == BackgroundClip::Text {
                continue;
            }
            let mode = layer_of(&style.background_blend_mode, li, rendrix_css::BlendMode::Normal);
            if blending && mode != rendrix_css::BlendMode::Normal {
                self.list.push(Item::PushLayer(LayerInfo { rect, opacity: 1.0, blend: mode, ..Default::default() }));
            }
            let (la, lr) = if clip == BackgroundClip::ContentBox && !propagated { clip_box(clip, style, rect, radii) } else { (area, img_radii) };
            // `background-attachment: fixed`: the layer is sized and positioned against the
            // viewport, then clipped to the box, so it stays put while the page scrolls.
            let fixed = layer_of(&style.background_attachment, li, rendrix_css::BackgroundAttachment::Scroll) == rendrix_css::BackgroundAttachment::Fixed;
            let (la, lr) = if fixed {
                self.list.push(Item::PushClip { rect: la, radius: lr[0].max(0.0) });
                ([0.0, 0.0, self.list.width, self.list.height], [0.0; 4])
            } else {
                (la, lr)
            };
            match img {
                BackgroundImage::Url(url) => self.paint_background_image(url, style, li, la, lr),
                _ => self.paint_gradient_layer(img, style, li, la, lr),
            }
            if fixed {
                self.list.push(Item::PopClip);
            }
            if blending && mode != rendrix_css::BlendMode::Normal {
                self.list.push(Item::PopLayer);
            }
        }
        if blending {
            self.list.push(Item::PopLayer);
        }
        for sh in style.box_shadow.iter().filter(|s| s.inset) {
            if Self::color_visible(sh.color) {
                let inner = [rect[0] + style.border_width[3], rect[1] + style.border_width[0], rect[2] - style.border_width[1] - style.border_width[3], rect[3] - style.border_width[0] - style.border_width[2]];
                self.list.push(Item::Shadow(ShadowItem {
                    rect: inner,
                    radii,
                    blur: sh.blur.max(0.5),
                    color: sh.color,
                    inset: true,
                    hole: [inner[0] + sh.dx + sh.spread, inner[1] + sh.dy + sh.spread, inner[2] - 2.0 * sh.spread, inner[3] - 2.0 * sh.spread],
                }));
            }
        }
        if border_image {
            self.paint_border_image(style, rect);
        }
    }

    /// True when the box has a `border-image` source that can paint now.
    fn border_image_ready(&self, style: &ComputedStyle) -> bool {
        match &style.border_image.source {
            None => false,
            Some(BackgroundImage::Url(u)) => self.engine.image_entry(u).is_some_and(|i| i.width > 0 && i.height > 0),
            Some(_) => true,
        }
    }

    /// `border-image`: the source cut into nine slices by `border-image-slice`, drawn into the
    /// border area (grown by `border-image-outset`, sized by `border-image-width`). Edges and
    /// the middle stretch, repeat, round or space per `border-image-repeat`; the middle draws
    /// only with `fill`. Gradients paint across the whole area, masked to the same regions.
    fn paint_border_image(&mut self, style: &ComputedStyle, rect: [f32; 4]) {
        use rendrix_css::{BorderImageRepeat as R, BorderImageValue as V};
        let bi = &style.border_image;
        let Some(src) = &bi.source else { return };
        let bw = style.border_width;
        let outset: [f32; 4] = std::array::from_fn(|i| match bi.outset[i] {
            V::Number(n) => n * bw[i],
            V::Dim(d) => d.resolve(0.0).unwrap_or(0.0),
            V::Auto => 0.0,
        });
        let outer = [rect[0] - outset[3], rect[1] - outset[0], rect[2] + outset[1] + outset[3], rect[3] + outset[0] + outset[2]];
        if outer[2] <= 0.0 || outer[3] <= 0.0 {
            return;
        }
        let (image, iw, ih) = match src {
            BackgroundImage::Url(u) => match self.engine.image_entry(u) {
                Some(e) => (Some(e.id), e.width as f32, e.height as f32),
                None => return,
            },
            _ => (None, outer[2], outer[3]),
        };
        // Slices in source pixels: top/bottom against the height, left/right against the width.
        let along = |i: usize| if i % 2 == 0 { ih } else { iw };
        let slice: [f32; 4] = std::array::from_fn(|i| {
            let v = match bi.slice[i] {
                V::Number(n) => n,
                V::Dim(d) => d.resolve(along(i)).unwrap_or(0.0),
                V::Auto => 0.0,
            };
            v.clamp(0.0, along(i))
        });
        let mut width: [f32; 4] = std::array::from_fn(|i| match bi.width[i] {
            V::Number(n) => n * bw[i],
            V::Dim(d) => d.resolve(if i % 2 == 0 { outer[3] } else { outer[2] }).unwrap_or(0.0),
            V::Auto => slice[i],
        });
        // Opposite widths that overlap scale down together.
        let f = (outer[2] / (width[1] + width[3]).max(1e-3)).min(outer[3] / (width[0] + width[2]).max(1e-3)).min(1.0);
        width = width.map(|w| w * f);
        let sx = [0.0, slice[3], (iw - slice[1]).max(slice[3]), iw];
        let sy = [0.0, slice[0], (ih - slice[2]).max(slice[0]), ih];
        let dx = [outer[0], outer[0] + width[3], outer[0] + outer[2] - width[1], outer[0] + outer[2]];
        let dy = [outer[1], outer[1] + width[0], outer[1] + outer[3] - width[2], outer[1] + outer[3]];
        // Tile positions and size along one axis for a region of length `len` filled with a
        // tile of natural length `tile`.
        let tiles = |mode: R, start: f32, len: f32, tile: f32| -> Vec<(f32, f32)> {
            if len <= 0.0 {
                return vec![];
            }
            if tile <= 0.0 || mode == R::Stretch {
                return vec![(start, len)];
            }
            match mode {
                R::Round => {
                    let n = (len / tile).round().max(1.0);
                    (0..n as usize).map(|k| (start + k as f32 * len / n, len / n)).collect()
                }
                R::Space => {
                    let n = (len / tile).floor();
                    if n < 1.0 {
                        return vec![];
                    }
                    let gap = (len - n * tile) / (n + 1.0);
                    (0..n as usize).map(|k| (start + gap + k as f32 * (tile + gap), tile)).collect()
                }
                _ => {
                    // Repeat: centred, clipped at both ends.
                    let n = (len / tile).ceil() as i32 | 1;
                    let first = start + (len - n as f32 * tile) / 2.0;
                    (0..n).map(|k| (first + k as f32 * tile, tile)).collect()
                }
            }
        };
        for j in 0..3 {
            for i in 0..3 {
                if i == 1 && j == 1 && !bi.fill {
                    continue;
                }
                let d = [dx[i], dy[j], dx[i + 1] - dx[i], dy[j + 1] - dy[j]];
                let sr = [sx[i], sy[j], sx[i + 1] - sx[i], sy[j + 1] - sy[j]];
                if d[2] <= 0.0 || d[3] <= 0.0 || sr[2] <= 0.0 || sr[3] <= 0.0 {
                    continue;
                }
                self.list.push(Item::PushClip { rect: d, radius: 0.0 });
                match image {
                    Some(img) => {
                        // Edge tiles keep the source's aspect at the edge's thickness; the middle
                        // takes its scale from the top and left edges.
                        let scale_x = if j == 1 && i != 1 { d[2] / sr[2] } else if i == 1 && j != 1 { d[3] / sr[3] } else if width[0] > 0.0 && slice[0] > 0.0 { width[0] / slice[0] } else { d[3] / sr[3] };
                        let scale_y = if i == 1 && j != 1 { d[3] / sr[3] } else if j == 1 && i != 1 { d[2] / sr[2] } else if width[3] > 0.0 && slice[3] > 0.0 { width[3] / slice[3] } else { d[2] / sr[2] };
                        let xs = if i == 1 { tiles(bi.repeat[0], d[0], d[2], sr[2] * scale_x) } else { vec![(d[0], d[2])] };
                        let ys = if j == 1 { tiles(bi.repeat[1], d[1], d[3], sr[3] * scale_y) } else { vec![(d[1], d[3])] };
                        let uv = [sr[0] / iw, sr[1] / ih, sr[2] / iw, sr[3] / ih];
                        for &(y, h) in &ys {
                            for &(x, w) in &xs {
                                self.list.push(Item::Image(ImageItem { image: img, rect: [x, y, w, h], radii: [0.0; 4], uv }));
                            }
                        }
                    }
                    None => {
                        if let Some(g) = resolve_gradient(src, outer) {
                            self.list.push(Item::Rect(RectItem { rect: outer, radii: [0.0; 4], fill: Fill::Gradient(g), border: None }));
                        }
                    }
                }
                self.list.push(Item::PopClip);
            }
        }
    }

    /// `background-clip: text`: the background layers that clip to text, painted through a
    /// mask of the element's glyphs (its own text and its descendants'). The mask is the
    /// normal paint of the content with everything but text dropped and the text made opaque;
    /// the background composites onto it with `source-in`.
    fn paint_text_clipped_background(&mut self, node: &LayoutNode, style: &ComputedStyle, b: &BoxLayout, rect: [f32; 4], origin: (f32, f32)) {
        let radii = resolve_radii(style, b.width, b.height);
        let (hits, scrolls) = (self.hits.len(), self.scrolls.len());
        self.list.push(Item::PushLayer(LayerInfo { rect, opacity: 1.0, isolate: true, ..Default::default() }));
        let start = self.list.items.len();
        let was = std::mem::replace(&mut self.text_mask, true);
        self.paint_content(node, style, b, rect, true);
        self.paint_children(node, style, b, rect, origin);
        self.text_mask = was;
        self.hits.truncate(hits);
        self.scrolls.truncate(scrolls);
        let painted = self.list.items.split_off(start);
        for item in painted {
            match item {
                Item::Text(t) => self.list.push(Item::Text(TextItem { content: Arc::new(opaque_text(&t.content)), ..t })),
                Item::PushClip { .. } | Item::PushEllipseClip { .. } | Item::PopClip | Item::PushTransform(_) | Item::PopTransform => self.list.push(item),
                _ => {}
            }
        }
        self.list.push(Item::PushLayer(LayerInfo { rect, opacity: 1.0, blend: rendrix_css::BlendMode::SourceIn, ..Default::default() }));
        let n = style.background_images.len();
        if layer_of(&style.background_clip, n.max(1) - 1, BackgroundClip::BorderBox) == BackgroundClip::Text && Self::color_visible(style.background_color) {
            self.list.push(Item::Rect(RectItem { rect, radii, fill: Fill::Solid(style.background_color), border: None }));
        }
        for (li, img) in style.background_images.iter().enumerate().rev() {
            if layer_of(&style.background_clip, li, BackgroundClip::BorderBox) != BackgroundClip::Text {
                continue;
            }
            match img {
                BackgroundImage::Url(url) => self.paint_background_image(url, style, li, rect, radii),
                _ => self.paint_gradient_layer(img, style, li, rect, radii),
            }
        }
        self.list.push(Item::PopLayer);
        self.list.push(Item::PopLayer);
    }

    /// `-webkit-text-stroke`: copies of the glyphs in the stroke colour, offset around a
    /// circle of the stroke width, beneath the fill. With a transparent fill the glyph
    /// interiors are erased again (`destination-out`), leaving outlined text.
    fn paint_text_stroke(&mut self, style: &ComputedStyle, content: &Arc<InlineContent>, x: f32, y: f32, width: f32, rect: [f32; 4]) {
        let w = style.text_stroke_width;
        let stroke = style.text_stroke_color.unwrap_or(style.color);
        if stroke.a <= 0.0 {
            return;
        }
        let tinted = |c: Color| {
            let runs = content
                .runs
                .iter()
                .map(|r| {
                    let mut s = (*r.style).clone();
                    s.color = c;
                    s.text_fill_color = None;
                    s.text_decoration.underline = false;
                    s.text_decoration.overline = false;
                    s.text_decoration.line_through = false;
                    InlineRun { text: r.text.clone(), style: Arc::new(s), node: r.node, is_break: r.is_break }
                })
                .collect();
            let mut out = InlineContent::new(runs, content.container.clone());
            out.float_wrap = content.float_wrap.clone();
            Arc::new(out)
        };
        let fill = style.text_fill_color.unwrap_or(style.color);
        let hollow = fill.a < 1.0;
        let pad = w * 2.0 + style.font_size;
        let area = [rect[0] - pad, rect[1] - pad, rect[2] + 2.0 * pad, rect[3] + 2.0 * pad];
        if hollow {
            self.list.push(Item::PushLayer(LayerInfo { rect: area, opacity: 1.0, isolate: true, ..Default::default() }));
        }
        let ring = tinted(stroke);
        let steps = if w <= 1.5 { 8 } else { 16 };
        // A real stroke is centred on the outline. Over an opaque fill only the outer half
        // shows; hollow text loses the inner half to the erase, so reach the full width out.
        let r = if hollow { w } else { w * 0.5 };
        for k in 0..steps {
            let a = std::f32::consts::TAU * k as f32 / steps as f32;
            self.list.push(Item::Text(TextItem { content: ring.clone(), x: x + r * a.cos(), y: y + r * a.sin(), width }));
        }
        if hollow {
            self.list.push(Item::PushLayer(LayerInfo { rect: area, opacity: 1.0, blend: rendrix_css::BlendMode::DestinationOut, ..Default::default() }));
            self.list.push(Item::Text(TextItem { content: tinted(Color::WHITE), x, y, width }));
            self.list.push(Item::PopLayer);
            self.list.push(Item::PopLayer);
        }
    }

    fn paint_background_image(&mut self, url: &str, style: &ComputedStyle, layer: usize, area: [f32; 4], radii: [f32; 4]) {
        let Some(img) = self.engine.image_entry(url) else { return };
        let (iw, ih) = (img.width as f32, img.height as f32);
        if iw <= 0.0 || ih <= 0.0 || area[2] <= 0.0 || area[3] <= 0.0 {
            return;
        }
        let id = img.id;
        let (tw, th) = bg_tile_size(layer_of(&style.background_size, layer, BackgroundSize::Auto), area, Some((iw, ih)));
        let tiles = bg_tiles(style, layer, area, tw, th);
        self.list.push(Item::PushClip { rect: area, radius: radii[0] });
        for (x, y) in tiles {
            self.list.push(Item::Image(ImageItem { image: id, rect: [x, y, tw, th], radii: [0.0; 4], uv: [0.0, 0.0, 1.0, 1.0] }));
        }
        self.list.push(Item::PopClip);
    }

    /// One gradient background layer: sized, positioned and tiled like an image whose
    /// natural size is the painting area (`background-size` / `-position` / `-repeat`).
    fn paint_gradient_layer(&mut self, img: &BackgroundImage, style: &ComputedStyle, layer: usize, area: [f32; 4], radii: [f32; 4]) {
        if area[2] <= 0.0 || area[3] <= 0.0 {
            return;
        }
        let (tw, th) = bg_tile_size(layer_of(&style.background_size, layer, BackgroundSize::Auto), area, None);
        if tw <= 0.0 || th <= 0.0 {
            return;
        }
        let tiles = bg_tiles(style, layer, area, tw, th);
        // A single tile that exactly covers the area keeps the box's rounded corners; any
        // other arrangement draws square tiles under a clip.
        let exact = tiles.len() == 1 && (tiles[0].0 - area[0]).abs() < 0.01 && (tiles[0].1 - area[1]).abs() < 0.01 && (tw - area[2]).abs() < 0.01 && (th - area[3]).abs() < 0.01;
        if !exact {
            self.list.push(Item::PushClip { rect: area, radius: radii[0] });
        }
        for (x, y) in tiles {
            let rect = [x, y, tw, th];
            if let Some(g) = resolve_gradient(img, rect) {
                self.list.push(Item::Rect(RectItem { rect, radii: if exact { radii } else { [0.0; 4] }, fill: Fill::Gradient(g), border: None }));
            }
        }
        if !exact {
            self.list.push(Item::PopClip);
        }
    }

    fn paint_content(&mut self, node: &LayoutNode, style: &ComputedStyle, b: &BoxLayout, rect: [f32; 4], visible: bool) {
        let engine = self.engine;
        let content_x = rect[0] + b.border[3] + b.padding[3];
        let content_y = rect[1] + b.border[0] + b.padding[0];
        let content_w = (b.width - b.border[1] - b.border[3] - b.padding[1] - b.padding[3]).max(0.0);
        let content_h = (b.height - b.border[0] - b.border[2] - b.padding[0] - b.padding[2]).max(0.0);
        // Single-line inputs centre their text vertically (the clip stays the content box).
        let text_dy = if node.id & ANON == 0 && engine.doc.tag(node.id as NodeId) == Some("input") && matches!(node.kind, LayoutKind::Text(_)) {
            crate::single_line_offset(style, content_h)
        } else {
            0.0
        };
        match &node.kind {
            LayoutKind::Text(content) => {
                let is_real = node.id & ANON == 0;
                let dom = if is_real { Some(node.id as NodeId) } else { None };
                let control = dom.filter(|d| engine.doc.is_text_control(*d) || engine.doc.tag(*d) == Some("textarea"));
                let mut tx = content_x;
                let mut clipped = false;
                if let Some(c) = control {
                    self.list.push(Item::PushClip { rect: [content_x, content_y, content_w, content_h], radius: 0.0 });
                    clipped = true;
                    let focused = engine.doc.element(c).is_some_and(|e| e.flags.focus);
                    if focused && engine.doc.tag(c) == Some("input") {
                        // Keep the caret inside the visible field.
                        let sel = engine.doc.element(c).unwrap().form.selection_end;
                        let (cx, _, _) = engine.caret_geometry(content, None, sel);
                        tx -= engine.input_scroll(c, cx, content_w);
                    }
                }
                let content_y = content_y + text_dy;
                let width = if control.is_some() && engine.doc.tag(control.unwrap()) == Some("input") { 1.0e5 } else { content_w };
                // `text-overflow: ellipsis` truncates single-line text with `…` when it
                // would overflow the content box (controls keep their own scrolling).
                let display_content: Arc<InlineContent> = if control.is_none() {
                    clamp_content(&ellipsize_content(content, content_w, engine), content_w, engine)
                } else {
                    content.clone()
                };
                if visible {
                    // `text-shadow` renders as shadow-tinted copies beneath the text
                    // Blur only the tinted glyph layer, keeping the foreground sharp.
                    for sh in style.text_shadow.iter().rev() {
                        if sh.color.a <= 0.0 || self.text_mask {
                            continue;
                        }
                        let col = sh.color;
                        if sh.blur > 0.0 {
                            let sigma = sh.blur * 0.5;
                            let pad = (3.0 * sigma).ceil();
                            self.list.push(Item::PushLayer(LayerInfo {
                                rect: [content_x + sh.dx - pad, content_y + sh.dy - pad,
                                       content_w + 2.0 * pad, content_h + 2.0 * pad],
                                opacity: 1.0,
                                filter: vec![rendrix_css::FilterOp::Blur(sigma)],
                                ..Default::default()
                            }));
                        }
                        let runs = display_content
                            .runs
                            .iter()
                            .map(|r| {
                                let mut s = (*r.style).clone();
                                s.color = col;
                                s.text_fill_color = None;
                                InlineRun { text: r.text.clone(), style: Arc::new(s), node: r.node, is_break: r.is_break }
                            })
                            .collect::<Vec<_>>();
                        let mut shadow = InlineContent::new(runs, display_content.container.clone());
                        shadow.float_wrap = display_content.float_wrap.clone();
                        self.list.push(Item::Text(TextItem { content: Arc::new(shadow), x: tx + sh.dx, y: content_y + sh.dy, width }));
                        if sh.blur > 0.0 {
                            self.list.push(Item::PopLayer);
                        }
                    }
                    if style.text_stroke_width > 0.0 && !self.text_mask {
                        self.paint_text_stroke(style, &display_content, tx, content_y, width, rect);
                    }
                    self.list.push(Item::Text(TextItem { content: display_content.clone(), x: tx, y: content_y, width }));
                }
                // Text selection + caret for focused text controls.
                if let (Some(c), true) = (control, visible) {
                    let el = engine.doc.element(c).unwrap();
                    if el.flags.focus {
                        let (s, e) = (el.form.selection_start, el.form.selection_end);
                        let w = if engine.doc.tag(c) == Some("input") { None } else { Some(content_w) };
                        let show_caret = engine.caret_visible() && s == e;
                        if s != e || show_caret {
                            // One paragraph lookup serves selection geometry and the caret
                            // (previously each query re-hashed the full text for its own lookup).
                            let mut ts = engine.text_borrow();
                            let para = ts.paragraph(content, w);
                            if s != e {
                                for r in ts.selection_rects_in(&para, s, e) {
                                    self.list.push(Item::Rect(RectItem { rect: [tx + r[0], content_y + r[1], r[2], r[3]], radii: [0.0; 4], fill: Fill::Solid(Color::rgba(0.10, 0.45, 0.91, 0.30)), border: None }));
                                }
                            }
                            if show_caret {
                                let fallback_h = content.container.line_height.resolve(content.container.font_size);
                                let (cx, cy, ch) = ts.caret_in(&para, e, fallback_h);
                                let col = style.caret_color.unwrap_or(style.color);
                                self.list.push(Item::Rect(RectItem { rect: [tx + cx, content_y + cy, 1.0, ch], radii: [0.0; 4], fill: Fill::Solid(col), border: None }));
                            }
                        }
                    }
                }
                if clipped {
                    self.list.push(Item::PopClip);
                }
                // Hit regions for inline elements nested in the paragraph.
                let para = engine.text_borrow().paragraph(&display_content, Some(width));
                for seg in &para.segments {
                    let Some(run) = display_content.runs.get(seg.run) else { continue };
                    if run.node != node.id && run.node & ANON == 0 {
                        let r = [tx + seg.x, content_y + seg.line_top, seg.w, seg.line_height];
                        self.add_hit(run.node as NodeId, r, &run.style);
                    }
                }
            }
            LayoutKind::Replaced { .. } => {
                if !visible {
                    return;
                }
                let tag = node.id as NodeId;
                if engine.doc.tag(tag) == Some("img") {
                    if let Some(img) = engine.doc.get_attr(tag, "src").and_then(|s| engine.image_entry(s)) {
                        let radii = resolve_radii(style, b.width, b.height);
                        if let Some(item) = replaced_quad(img.id, img.width as f32, img.height as f32, [content_x, content_y, content_w, content_h], radii, style) {
                            self.list.push(item);
                        }
                    }
                }
                // A playing <video>: its current picture is a GPU texture keyed by the node, so it
                // paints exactly like <img> — intrinsic size from the frame (which layout already
                // used) and the same `object-fit` geometry.
                if engine.doc.tag(tag) == Some("video") {
                    if let Some((vw, vh)) = engine.video_size(tag) {
                        let radii = resolve_radii(style, b.width, b.height);
                        if let Some(item) = replaced_quad(rendrix_gfx::video_image_id(tag), vw as f32, vh as f32, [content_x, content_y, content_w, content_h], radii, style) {
                            self.list.push(item);
                        }
                    }
                }
                // Inline `<svg>`: rasterized on the CPU at the content-box size (viewBox
                // letterboxing happens inside the rasterizer) and composited as one
                // textured quad, so clips/transforms/opacity apply like any image.
                // The raster is cached by markup + size; DOM or layout changes re-rasterize.
                if engine.doc.tag(tag) == Some("svg") {
                    if content_w > 0.0 && content_h > 0.0 {
                        let html = engine.doc.outer_html(tag);
                        let (tw, th) = (content_w.round().clamp(1.0, 2048.0) as u32, content_h.round().clamp(1.0, 2048.0) as u32);
                        if let Some(img) = engine.inline_svg_entry(tag, &html, tw, th) {
                            let radii = resolve_radii(style, b.width, b.height);
                            self.list.push(Item::Image(ImageItem { image: img.id, rect: [content_x, content_y, content_w, content_h], radii, uv: [0.0, 0.0, 1.0, 1.0] }));
                        }
                    }
                }
                // 3D scene viewport (R6.2 v1): `<rendrix-scene>` or `<canvas data-3d>`
                // hosts the GPU scene registered under this node's id. The scene takes
                // over the surface (no 2D bitmap composite for data-3d canvases) and
                // composites into the border-box rect.
                let is_scene = engine.doc.tag(tag) == Some("rendrix-scene")
                    || (engine.doc.tag(tag) == Some("canvas") && engine.doc.has_attr(tag, "data-3d"));
                if is_scene {
                    if rect[2] > 0.0 && rect[3] > 0.0 {
                        self.list.push(Item::Scene3D(Scene3DItem { scene_id: tag as u64, rect }));
                    }
                // Canvas 2D (A3): composite the GPU target as a plain textured quad. Clips,
                // transforms and opacity apply through the shared flatten path; the intrinsic
                // size comes from the width/height attributes (default 300x150). Zero-area
                // canvases emit nothing and own no texture.
                } else if engine.doc.tag(tag) == Some("canvas") {
                    let dim = |name: &str, def: f32| {
                        engine
                            .doc
                            .get_attr(tag, name)
                            .and_then(|v| v.trim().parse::<f32>().ok())
                            .map(|v| v.max(0.0))
                            .unwrap_or(def)
                    };
                    if dim("width", 300.0) > 0.0 && dim("height", 150.0) > 0.0 && content_w > 0.0 && content_h > 0.0 {
                        let radii = resolve_radii(style, b.width, b.height);
                        self.list.push(Item::Image(ImageItem {
                            image: canvas_image_id(tag),
                            rect: [content_x, content_y, content_w, content_h],
                            radii,
                            uv: [0.0, 0.0, 1.0, 1.0],
                        }));
                    }
                    // Drain this canvas from the pending set: its draws are now displayed.
                    engine.canvases.note_painted(tag);
                }
            }
            LayoutKind::Box => {
                if !visible || node.id & ANON != 0 {
                    return;
                }
                let id = node.id as NodeId;
                // Range track and thumb.
                if let Some(range) = engine.doc.range_state(id).filter(|_| node.style.appearance != rendrix_css::Appearance::None) {
                    let disabled = engine.doc.has_attr(id, "disabled");
                    let accent = if disabled { Color::rgba(0.68, 0.68, 0.68, 1.0) } else { node.style.accent_color.unwrap_or(rendrix_css::DEFAULT_ACCENT) };
                    let rest = if node.style.color_scheme.is_dark(engine.dark) { Color::rgba(0.33, 0.33, 0.35, 1.0) } else { Color::rgba(0.82, 0.82, 0.84, 1.0) };
                    let axis = RangeAxis::of(&node.style, [content_x, content_y, content_w, content_h]);
                    let (thumb, near) = axis.thumb(range.fraction() as f32);
                    let track = 4.0f32.min(axis.cross);
                    let mid = axis.cross_start + axis.cross / 2.0;
                    // A rectangle given along the track (position, length) and across it (thickness).
                    let rect = |at: f32, len: f32, thick: f32| if axis.vertical { [mid - thick / 2.0, at, thick, len] } else { [at, mid - thick / 2.0, len, thick] };
                    let bar = |at: f32, len: f32, fill: Color| Item::Rect(RectItem { rect: rect(at, len, track), radii: [track / 2.0; 4], fill: Fill::Solid(fill), border: None });
                    self.list.push(bar(axis.start, axis.length, rest));
                    let centre = near + thumb / 2.0;
                    // The filled part runs from the minimum end to the thumb.
                    let (from, len) = if axis.reversed { (centre, axis.start + axis.length - centre) } else { (axis.start, centre - axis.start) };
                    self.list.push(bar(from, len, accent));
                    self.list.push(Item::Rect(RectItem { rect: rect(near, thumb, thumb), radii: [thumb / 2.0; 4], fill: Fill::Solid(accent), border: None }));
                    return;
                }
                // Checkbox / radio marks.
                if engine.doc.tag(id) == Some("input") && engine.doc.is_checked(id) && node.style.appearance != rendrix_css::Appearance::None {
                    let ty = engine.doc.get_attr(id, "type").unwrap_or("").to_ascii_lowercase();
                    // AccentColorText: white on dark accents, black on light ones.
                    let accent = node.style.accent_color.unwrap_or(rendrix_css::DEFAULT_ACCENT);
                    let white = Fill::Solid(if accent.contrast(Color::WHITE) >= accent.contrast(Color::BLACK) { Color::WHITE } else { Color::BLACK });
                    if ty == "checkbox" {
                        // A check built from two rotated bars.
                        let (cx, cy, s) = (content_x + content_w / 2.0, content_y + content_h / 2.0, content_w.min(content_h));
                        let bar = |angle: f32, ox: f32, oy: f32, len: f32| {
                            let m = mat_mul([1.0, 0.0, 0.0, 1.0, cx + ox, cy + oy], transform_matrix(&[rendrix_css::TransformOp::Rotate(angle)], (Dim::Px(0.0), Dim::Px(0.0)), 0.0, 0.0));
                            (m, len)
                        };
                        let thick = (s * 0.16).max(1.5);
                        for (m, len) in [bar(0.785, -s * 0.12, s * 0.02, s * 0.26), bar(-0.785, s * 0.10, s * 0.08, s * 0.5)] {
                            self.list.push(Item::PushTransform(m));
                            self.list.push(Item::Rect(RectItem { rect: [0.0, -thick / 2.0, len, thick], radii: [thick / 2.0; 4], fill: white.clone(), border: None }));
                            self.list.push(Item::PopTransform);
                        }
                    } else if ty == "radio" {
                        let d = content_w.min(content_h) * 0.4;
                        self.list.push(Item::Rect(RectItem { rect: [content_x + (content_w - d) / 2.0, content_y + (content_h - d) / 2.0, d, d], radii: [d / 2.0; 4], fill: white, border: None }));
                    }
                }
            }
        }
    }

    fn paint_children(&mut self, node: &LayoutNode, style: &ComputedStyle, b: &BoxLayout, rect: [f32; 4], _origin: (f32, f32)) {
        if node.children.is_empty() {
            return;
        }
        let engine = self.engine;
        let clips = style.clips_overflow() && node.id & ANON == 0 || node.id == self.root as u64;
        let is_root = node.id == self.root as u64;
        let mut child_origin = (rect[0], rect[1]);
        let mut pushed_clip = false;
        if clips && !is_root {
            let inner = [rect[0] + b.border[3], rect[1] + b.border[0], rect[2] - b.border[1] - b.border[3], rect[3] - b.border[0] - b.border[2]];
            let r = resolve_radii(style, b.width, b.height);
            self.list.push(Item::PushClip { rect: inner, radius: r[0].max(0.0) });
            let c = intersect(self.cur_clip(), aabb(self.cur_xf(), inner));
            self.clips.push(c);
            pushed_clip = true;
            let scrollable = matches!(style.overflow_y, Overflow::Scroll | Overflow::Auto) || matches!(style.overflow_x, Overflow::Scroll | Overflow::Auto);
            if scrollable {
                let max_y = (b.content_height - inner[3]).max(0.0);
                let max_x = (b.content_width - inner[2]).max(0.0);
                let (sx, sy) = engine.scroll_offset(node.id as NodeId, max_x, max_y);
                child_origin = (rect[0] - sx, rect[1] - sy);
                self.scrolls.push(ScrollInfo { node: node.id as NodeId, rect: inner, clip: self.cur_clip(), max_x, max_y });
            }
        }
        if is_root {
            let max_y = (b.content_height.max(b.height) - self.list.height).max(0.0);
            let (sx, sy) = engine.scroll_offset(node.id as NodeId, 0.0, max_y);
            child_origin = (rect[0] - sx, rect[1] - sy);
            self.scrolls.push(ScrollInfo { node: node.id as NodeId, rect: [0.0, 0.0, self.list.width, self.list.height], clip: [0.0, 0.0, self.list.width, self.list.height], max_x: 0.0, max_y });
        }

        // Stacking: negative z, in-flow, positioned/z=0, positive z.
        let mut order: Vec<(i32, i32, usize)> = Vec::with_capacity(node.children.len());
        for (i, c) in node.children.iter().enumerate() {
            let cs = &c.style;
            let positioned = cs.position != rendrix_css::Position::Static || cs.creates_stacking_context() || (c.id & ANON == 0 && engine.effect(c.id as NodeId).is_some());
            let z = if positioned { cs.z_index.unwrap_or(0) } else { 0 };
            let group = if !positioned { 1 } else if z < 0 { 0 } else if z == 0 { 2 } else { 3 };
            order.push((group, if group == 0 || group == 3 { z } else { 0 }, i));
        }
        order.sort();
        for (_, _, i) in order {
            self.paint_node(&node.children[i], child_origin, (b.width, b.height));
        }

        if pushed_clip {
            // Overlay scrollbar thumb.
            let scrollable_y = matches!(style.overflow_y, Overflow::Scroll | Overflow::Auto);
            if scrollable_y && style.scrollbar_width != rendrix_css::ScrollbarWidth::None {
                let inner = [rect[0] + b.border[3], rect[1] + b.border[0], rect[2] - b.border[1] - b.border[3], rect[3] - b.border[0] - b.border[2]];
                let max_y = (b.content_height - inner[3]).max(0.0);
                if max_y > 0.5 {
                    let (_, sy) = engine.scroll_offset(node.id as NodeId, 0.0, max_y);
                    let track = inner[3] - 4.0;
                    let thumb = (inner[3] / b.content_height * track).clamp(24.0, track);
                    let ty = inner[1] + 2.0 + (sy / max_y) * (track - thumb);
                    // `scrollbar-width: thin` narrows the bar; `scrollbar-color` sets thumb and track.
                    let w = if style.scrollbar_width == rendrix_css::ScrollbarWidth::Thin { 4.0 } else { 6.0 };
                    let (thumb_c, track_c) = style.scrollbar_color.unwrap_or((Color::rgba(0.5, 0.5, 0.5, 0.55), Color::TRANSPARENT));
                    let x = inner[0] + inner[2] - w - 2.0;
                    if track_c.a > 0.0 {
                        self.list.push(Item::Rect(RectItem { rect: [x, inner[1] + 2.0, w, track], radii: [w / 2.0; 4], fill: Fill::Solid(track_c), border: None }));
                    }
                    self.list.push(Item::Rect(RectItem { rect: [x, ty, w, thumb], radii: [w / 2.0; 4], fill: Fill::Solid(thumb_c), border: None }));
                }
            }
            self.list.push(Item::PopClip);
            self.clips.pop();
        }
    }
}

/// The track of a range input within its content box, along the axis its writing mode selects.
pub(crate) struct RangeAxis {
    pub vertical: bool,
    /// The minimum sits at the far (right or bottom) end.
    pub reversed: bool,
    pub start: f32,
    pub length: f32,
    pub cross_start: f32,
    pub cross: f32,
}

impl RangeAxis {
    pub fn of(style: &ComputedStyle, [x, y, w, h]: [f32; 4]) -> RangeAxis {
        let vertical = style.writing_mode.is_vertical();
        let reversed = style.direction == rendrix_css::Direction::Rtl;
        if vertical {
            RangeAxis { vertical, reversed, start: y, length: h, cross_start: x, cross: w }
        } else {
            RangeAxis { vertical, reversed, start: x, length: w, cross_start: y, cross: h }
        }
    }

    pub fn thumb_size(&self) -> f32 {
        self.cross.min(16.0).min(self.length).max(0.0)
    }

    /// Thumb diameter and its leading edge along the axis.
    pub fn thumb(&self, fraction: f32) -> (f32, f32) {
        let thumb = self.thumb_size();
        let fraction = if self.reversed { 1.0 - fraction } else { fraction };
        (thumb, self.start + (self.length - thumb) * fraction)
    }

    /// The fraction of the range under a pointer at `at` along the axis.
    pub fn fraction_at(&self, at: f32) -> Option<f32> {
        let thumb = self.thumb_size();
        let travel = self.length - thumb;
        if travel <= 0.0 {
            return None;
        }
        let f = ((at - self.start - thumb / 2.0) / travel).clamp(0.0, 1.0);
        Some(if self.reversed { 1.0 - f } else { f })
    }
}

/// Bounds of a box after its own transform, expressed in the parent's coordinate space.
fn transformed_bounds(style: &ComputedStyle, ext: [f32; 4], rect: [f32; 4]) -> [f32; 4] {
    let m = transform_matrix(&style.full_transform(), style.transform_origin, rect[2], rect[3]);
    let full = mat_mul(mat_mul([1.0, 0.0, 0.0, 1.0, rect[0], rect[1]], m), [1.0, 0.0, 0.0, 1.0, -rect[0], -rect[1]]);
    aabb(full, ext)
}

/// Layer `i`'s entry of a per-layer background list (CSS repeats the list as needed).
/// Renderer code for a border style: 1 dashed, 2 dotted, 3 double, 0 solid (everything else).
fn border_style_code(s: BorderStyle) -> u8 {
    match s {
        BorderStyle::Dashed => 1,
        BorderStyle::Dotted => 2,
        BorderStyle::Double => 3,
        _ => 0,
    }
}

/// `inset`/`outset`/`groove`/`ridge` as two-tone solid sides: the top and left darker for
/// `inset`/`groove`, the bottom and right darker for `outset`/`ridge`.
fn shaded_border_colors(styles: [BorderStyle; 4], colors: [Color; 4]) -> [Color; 4] {
    let shade = |c: Color, k: f32| Color { r: c.r * k, g: c.g * k, b: c.b * k, a: c.a };
    let mut out = colors;
    for side in 0..4 {
        let top_left = side == 0 || side == 3;
        let dark = match styles[side] {
            BorderStyle::Inset | BorderStyle::Groove => top_left,
            BorderStyle::Outset | BorderStyle::Ridge => !top_left,
            _ => continue,
        };
        out[side] = if dark { shade(colors[side], 0.55) } else { colors[side].lerp(Color { a: colors[side].a, ..Color::WHITE }, 0.25) };
    }
    out
}

/// The padding or content box of a border box (`background-clip`), with radii shrunk to match.
fn clip_box(clip: BackgroundClip, style: &ComputedStyle, rect: [f32; 4], radii: [f32; 4]) -> ([f32; 4], [f32; 4]) {
    let bw = style.border_width;
    let pad = |i: usize, basis: f32| if clip == BackgroundClip::ContentBox { style.padding[i].resolve(basis).unwrap_or(0.0) } else { 0.0 };
    let (t, r, bt, l) = (bw[0] + pad(0, rect[2]), bw[1] + pad(1, rect[2]), bw[2] + pad(2, rect[2]), bw[3] + pad(3, rect[2]));
    let inner = [rect[0] + l, rect[1] + t, (rect[2] - l - r).max(0.0), (rect[3] - t - bt).max(0.0)];
    let shrink = t.max(r).max(bt).max(l);
    (inner, radii.map(|v| (v - shrink).max(0.0)))
}

/// The same text with every glyph opaque white: a coverage mask.
fn opaque_text(content: &InlineContent) -> InlineContent {
    let runs = content
        .runs
        .iter()
        .map(|r| {
            let mut s = (*r.style).clone();
            s.color = Color::WHITE;
            s.text_fill_color = None;
            InlineRun { text: r.text.clone(), style: Arc::new(s), node: r.node, is_break: r.is_break }
        })
        .collect();
    let mut out = InlineContent::new(runs, content.container.clone());
    out.float_wrap = content.float_wrap.clone();
    out
}

fn layer_of<T: Copy>(list: &[T], i: usize, default: T) -> T {
    if list.is_empty() {
        default
    } else {
        list[i % list.len()]
    }
}

/// Tile size for a background layer. `natural` is the image's intrinsic size; gradients have
/// none and fill the area by default.
fn bg_tile_size(size: BackgroundSize, area: [f32; 4], natural: Option<(f32, f32)>) -> (f32, f32) {
    let (iw, ih) = natural.unwrap_or((area[2], area[3]));
    match size {
        BackgroundSize::Auto => (iw, ih),
        BackgroundSize::Cover => {
            let k = (area[2] / iw).max(area[3] / ih);
            (iw * k, ih * k)
        }
        BackgroundSize::Contain => {
            let k = (area[2] / iw).min(area[3] / ih);
            (iw * k, ih * k)
        }
        BackgroundSize::Explicit(w, h) => {
            let rw = w.resolve(area[2]);
            let rh = h.resolve(area[3]);
            match (rw, rh, natural) {
                (Some(w), Some(h), _) => (w, h),
                (Some(w), None, Some(_)) => (w, w * ih / iw),
                (None, Some(h), Some(_)) => (h * iw / ih, h),
                (Some(w), None, None) => (w, area[3]),
                (None, Some(h), None) => (area[2], h),
                (None, None, _) => (iw, ih),
            }
        }
    }
}

/// Tile origins for a layer of `tw`×`th` tiles positioned by `background-position` and
/// repeated by `background-repeat`, limited to tiles that intersect the area.
fn bg_tiles(style: &ComputedStyle, layer: usize, area: [f32; 4], tw: f32, th: f32) -> Vec<(f32, f32)> {
    const MAX_TILES: usize = 4096;
    let (posx, posy) = layer_of(&style.background_position, layer, (Dim::Percent(0.0), Dim::Percent(0.0)));
    let ox = area[0] + posx.resolve(area[2] - tw).unwrap_or(0.0);
    let oy = area[1] + posy.resolve(area[3] - th).unwrap_or(0.0);
    let (rx, ry) = match layer_of(&style.background_repeat, layer, BackgroundRepeat::Repeat) {
        BackgroundRepeat::Repeat => (true, true),
        BackgroundRepeat::RepeatX => (true, false),
        BackgroundRepeat::RepeatY => (false, true),
        BackgroundRepeat::NoRepeat => (false, false),
    };
    let span = |o: f32, start: f32, len: f32, t: f32, rep: bool| -> Vec<f32> {
        if !rep || t <= 0.0 {
            return vec![o];
        }
        let first = o - ((o - start) / t).ceil() * t;
        let n = (((start + len - first) / t).ceil() as usize).max(1);
        (0..n).map(|k| first + k as f32 * t).collect()
    };
    let xs = span(ox, area[0], area[2], tw, rx);
    let ys = span(oy, area[1], area[3], th, ry);
    if xs.len() * ys.len() > MAX_TILES {
        // Far too many tiles (a sub-pixel pattern): paint a single tile rather than stall.
        return vec![(ox, oy)];
    }
    let mut out = Vec::with_capacity(xs.len() * ys.len());
    for &y in &ys {
        for &x in &xs {
            if x < area[0] + area[2] && x + tw > area[0] && y < area[1] + area[3] && y + th > area[1] {
                out.push((x, y));
            }
        }
    }
    out
}

/// Resolve a CSS gradient against its tile `rect`: geometry in rect coordinates and stop
/// positions fixed up per CSS Images 3 (missing ends → 0/1, monotonic clamp, even spacing).
fn resolve_gradient(img: &BackgroundImage, rect: [f32; 4]) -> Option<Gradient> {
    let (w, h) = (rect[2], rect[3]);
    let center_of = |c: (Dim, Dim)| [rect[0] + c.0.resolve(w).unwrap_or(w * 0.5), rect[1] + c.1.resolve(h).unwrap_or(h * 0.5)];
    match img {
        BackgroundImage::LinearGradient { angle, stops, repeating, corner } => {
            let angle = match corner {
                Some([sx, sy]) => (*sx as f32 * h).atan2(-(*sy as f32) * w),
                None => *angle,
            };
            let len = (w * angle.sin()).abs() + (h * angle.cos()).abs();
            Some(Gradient { shape: GradientShape::Linear { angle }, stops: fixup_stops(stops, len.max(1e-3), *repeating), repeating: *repeating })
        }
        BackgroundImage::RadialGradient { stops, circle, size, center, repeating } => {
            let c = center_of(*center);
            let (cx, cy) = (c[0] - rect[0], c[1] - rect[1]);
            let (sx0, sx1, sy0, sy1) = (cx.abs(), (w - cx).abs(), cy.abs(), (h - cy).abs());
            let (near_x, far_x, near_y, far_y) = (sx0.min(sx1), sx0.max(sx1), sy0.min(sy1), sy0.max(sy1));
            let radii = match size {
                RadialSize::Explicit(a, b) => {
                    let rx = a.resolve(w).unwrap_or(0.0);
                    let ry = if *circle { rx } else { b.resolve(h).unwrap_or(rx) };
                    [rx, ry]
                }
                RadialSize::ClosestSide => {
                    if *circle {
                        [near_x.min(near_y); 2]
                    } else {
                        [near_x, near_y]
                    }
                }
                RadialSize::FarthestSide => {
                    if *circle {
                        [far_x.max(far_y); 2]
                    } else {
                        [far_x, far_y]
                    }
                }
                RadialSize::ClosestCorner | RadialSize::FarthestCorner => {
                    let (dx, dy) = if matches!(size, RadialSize::ClosestCorner) { (near_x, near_y) } else { (far_x, far_y) };
                    if *circle {
                        [(dx * dx + dy * dy).sqrt(); 2]
                    } else {
                        // Same aspect ratio as the side-based ellipse, scaled to hit the corner.
                        let k = std::f32::consts::SQRT_2;
                        [dx * k, dy * k]
                    }
                }
            };
            if radii[0] <= 0.0 || radii[1] <= 0.0 {
                return None;
            }
            Some(Gradient { shape: GradientShape::Radial { center: c, radii }, stops: fixup_stops(stops, radii[0], *repeating), repeating: *repeating })
        }
        BackgroundImage::ConicGradient { stops, from, center, repeating } => {
            Some(Gradient { shape: GradientShape::Conic { center: center_of(*center), from: *from }, stops: fixup_stops(stops, 1.0, *repeating), repeating: *repeating })
        }
        BackgroundImage::Url(_) => None,
    }
}

/// CSS colour-stop fix-up: px positions become fractions of `len`, a missing first/last
/// position is 0/1 (non-repeating), each position is at least the largest before it, and runs
/// of unpositioned stops are spread evenly between their positioned neighbours.
fn fixup_stops(stops: &[rendrix_css::GradientStop], len: f32, repeating: bool) -> Vec<(Color, f32)> {
    let n = stops.len();
    let mut pos: Vec<Option<f32>> = stops.iter().map(|s| s.px.map(|px| px / len).or(s.pos)).collect();
    if n == 0 {
        return Vec::new();
    }
    if pos[0].is_none() {
        pos[0] = Some(0.0);
    }
    if pos[n - 1].is_none() {
        pos[n - 1] = Some(if repeating { pos[0].unwrap_or(0.0).max(1.0) } else { 1.0 });
    }
    let mut maxp = f32::MIN;
    for p in pos.iter_mut().flatten() {
        if *p < maxp {
            *p = maxp;
        }
        maxp = *p;
    }
    let mut i = 0;
    while i < n {
        if pos[i].is_none() {
            let start = i - 1;
            let mut end = i;
            while pos[end].is_none() {
                end += 1;
            }
            let (a, b) = (pos[start].unwrap_or(0.0), pos[end].unwrap_or(1.0));
            for (k, slot) in pos.iter_mut().enumerate().take(end).skip(i) {
                *slot = Some(a + (b - a) * (k - start) as f32 / (end - start) as f32);
            }
            i = end;
        }
        i += 1;
    }
    stops.iter().zip(pos).map(|(s, p)| (s.color, p.unwrap_or(0.0))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MapAssets;
    use rendrix_dom::Document;

    fn engine(html: &str, css: &str, w: f32, h: f32) -> Engine {
        let src = format!("<html><head><style>{css}</style></head><body>{html}</body></html>");
        let mut e = Engine::with_document(Document::parse(&src), Box::new(MapAssets::default()));
        e.set_viewport(w, h, 1.0);
        e.update(0.0);
        e
    }

    /// CSS `opacity` isolates a group: the box plus its children render into one offscreen
    /// layer carrying the group opacity, rather than a per-item alpha stack.
    #[test]
    fn opacity_uses_isolated_group_layer() {
        let e = engine(r#"<div id="a" style="opacity:0.5"></div>"#, "body{margin:0}", 200.0, 200.0);
        let layers: Vec<&LayerInfo> = e
            .display_list()
            .items
            .iter()
            .filter_map(|i| if let Item::PushLayer(info) = i { Some(info) } else { None })
            .collect();
        assert!(
            layers.iter().any(|info| (info.opacity - 0.5).abs() < 1e-3),
            "expected a PushLayer carrying group opacity 0.5, got {layers:?}"
        );
        // This document has no mask, so any PushOpacity would be the old opacity path.
        assert!(
            !e.display_list().items.iter().any(|i| matches!(i, Item::PushOpacity(_))),
            "plain opacity must not emit a per-item PushOpacity"
        );
    }

    #[test]
    fn opaque_box_emits_no_layer() {
        let e = engine(r#"<div id="a" style="opacity:1"></div>"#, "body{margin:0}", 200.0, 200.0);
        assert!(!e.display_list().has_layers, "an opaque box must not create a layer");
        assert!(
            !e.display_list().items.iter().any(|i| matches!(i, Item::PushLayer(_) | Item::PushOpacity(_))),
            "an opaque box must emit neither a layer nor a per-item opacity"
        );
    }
}
