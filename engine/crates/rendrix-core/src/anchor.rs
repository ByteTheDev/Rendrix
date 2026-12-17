//! CSS anchor positioning, resolved after layout.
//!
//! `anchor-name` marks boxes as anchors. An absolutely positioned box places itself against
//! one through `anchor()` in its insets, `anchor-size()` in its width/height, or
//! `position-area`, and can name `position-try-fallbacks` to flip to the other side when
//! the first placement overflows the viewport.
//!
//! Layout runs first with those values at their fallbacks. This pass then reads the anchors'
//! boxes, patches sizes that come from `anchor-size()` (and lays out once more when one
//! changed), and moves each anchored box to its place. Descendants move with it because
//! box positions are parent-relative.

use crate::{Engine, Measurer};
use rendrix_css::style::anchor_region as region;
use rendrix_css::{AnchorTry, ComputedStyle, Dim, LengthContext};
use rendrix_layout::{LayoutEngine, LayoutNode, LayoutResult};
use std::collections::HashMap;
use std::sync::Arc;

fn uses_anchors(s: &ComputedStyle) -> bool {
    !s.anchor_exprs.is_empty() || s.position_area.is_some()
}

fn any_anchored(n: &LayoutNode) -> bool {
    uses_anchors(&n.style) || n.children.iter().any(any_anchored)
}

struct Geometry {
    /// Border boxes in page coordinates (scroll offsets and transforms ignored).
    rects: HashMap<u64, [f32; 4]>,
    /// Anchor name to border box; the last box in tree order wins.
    anchors: HashMap<String, [f32; 4]>,
    /// Anchored boxes in tree order, with their layout parent.
    anchored: Vec<(u64, u64)>,
}

fn measure(root: &LayoutNode, res: &LayoutResult) -> Geometry {
    fn walk(n: &LayoutNode, parent: Option<u64>, origin: (f32, f32), res: &LayoutResult, g: &mut Geometry) {
        let Some(b) = res.boxes.get(&n.id) else { return };
        let r = [origin.0 + b.x, origin.1 + b.y, b.width, b.height];
        g.rects.insert(n.id, r);
        for name in &n.style.anchor_name {
            g.anchors.insert(name.clone(), r);
        }
        if let Some(p) = parent {
            if uses_anchors(&n.style) {
                g.anchored.push((n.id, p));
            }
        }
        for c in &n.children {
            walk(c, Some(n.id), (r[0], r[1]), res, g);
        }
    }
    let mut g = Geometry { rects: HashMap::new(), anchors: HashMap::new(), anchored: Vec::new() };
    walk(root, None, (0.0, 0.0), res, &mut g);
    g
}

fn find<'a>(n: &'a LayoutNode, id: u64) -> Option<&'a LayoutNode> {
    if n.id == id {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, id))
}

fn find_mut(n: &mut LayoutNode, id: u64) -> Option<&mut LayoutNode> {
    if n.id == id {
        return Some(n);
    }
    n.children.iter_mut().find_map(|c| find_mut(c, id))
}

/// Where one anchored box is resolved: its containing block (the parent's padding box) and
/// the axis flips of the placement being tried.
struct Ctx<'a> {
    style: &'a ComputedStyle,
    anchors: &'a HashMap<String, [f32; 4]>,
    cb: [f32; 4],
    flip_x: bool,
    flip_y: bool,
}

impl Ctx<'_> {
    fn anchor(&self, name: Option<&str>) -> Option<[f32; 4]> {
        let name = name.map(str::to_string).or_else(|| self.style.position_anchor.clone())?;
        self.anchors.get(&name).copied()
    }

    /// `anchor(<name>? <side>, <fallback>?)` for inset slot `slot` (0..4), in px from the
    /// containing block's edge on that side.
    fn anchor_fn(&self, args: &str, slot: u8) -> Option<f32> {
        let (main, _) = split_fallback(args);
        let toks: Vec<String> = main.split_whitespace().map(|t| t.to_ascii_lowercase()).collect();
        let name = toks.iter().find(|t| t.starts_with("--")).map(String::as_str);
        let side = toks.iter().find(|t| !t.starts_with("--"))?;
        let a = self.anchor(name)?;
        let vertical = slot == 0 || slot == 2;
        let start_slot = slot == 0 || slot == 3;
        let flipped = if vertical { self.flip_y } else { self.flip_x };
        let mut f = match side.as_str() {
            "top" | "left" | "start" | "self-start" => 0.0,
            "bottom" | "right" | "end" | "self-end" => 1.0,
            "center" => 0.5,
            "inside" => if start_slot { 0.0 } else { 1.0 },
            "outside" => if start_slot { 1.0 } else { 0.0 },
            p if p.ends_with('%') => p.trim_end_matches('%').parse::<f32>().ok()? / 100.0,
            _ => return None,
        };
        // A physical side on the wrong axis is invalid.
        if vertical && matches!(side.as_str(), "left" | "right") || !vertical && matches!(side.as_str(), "top" | "bottom") {
            return None;
        }
        // `inside`/`outside` follow the slot, which the flip already moved.
        if flipped && !matches!(side.as_str(), "inside" | "outside") {
            f = 1.0 - f;
        }
        let (a0, alen, c0, clen) = if vertical { (a[1], a[3], self.cb[1], self.cb[3]) } else { (a[0], a[2], self.cb[0], self.cb[2]) };
        let pos = a0 + f * alen;
        Some(if start_slot { pos - c0 } else { c0 + clen - pos })
    }

    /// `anchor-size(<name>? <size>?, <fallback>?)` for size slot 4 (width) or 5 (height).
    fn anchor_size_fn(&self, args: &str, slot: u8) -> Option<f32> {
        let (main, _) = split_fallback(args);
        let toks: Vec<String> = main.split_whitespace().map(|t| t.to_ascii_lowercase()).collect();
        let name = toks.iter().find(|t| t.starts_with("--")).map(String::as_str);
        let a = self.anchor(name)?;
        let horizontal = match toks.iter().find(|t| !t.starts_with("--")).map(String::as_str) {
            Some("width" | "inline" | "self-inline") => true,
            Some("height" | "block" | "self-block") => false,
            None => slot == 4,
            _ => return None,
        };
        Some(if horizontal { a[2] } else { a[3] })
    }

    /// Replace every `anchor()`/`anchor-size()` in `expr` with px, using the fallback where
    /// an anchor is missing. `None` when one has neither.
    fn substitute(&self, expr: &str, slot: u8) -> Option<String> {
        let mut out = String::new();
        let mut rest = expr;
        loop {
            let lower = rest.to_ascii_lowercase();
            let hit = [("anchor-size(", true), ("anchor(", false)]
                .into_iter()
                .filter_map(|(pat, size)| lower.find(pat).map(|i| (i, pat.len(), size)))
                .min_by_key(|h| h.0);
            let Some((i, plen, size)) = hit else {
                out.push_str(rest);
                return Some(out);
            };
            out.push_str(&rest[..i]);
            let open = i + plen;
            let close = matching_paren(&rest[open..])? + open;
            let args = &rest[open..close];
            let v = if size { self.anchor_size_fn(args, slot) } else { self.anchor_fn(args, slot) };
            match v {
                Some(px) => out.push_str(&format!("{px}px")),
                None => {
                    let fb = split_fallback(args).1?;
                    out.push_str(&self.substitute(fb, slot)?);
                }
            }
            rest = &rest[close + 1..];
        }
    }
}

/// Byte offset of the `)` closing a group whose `(` was just before `s`.
fn matching_paren(s: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(i),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Split a function's arguments at the first top-level comma: `(main, fallback)`.
fn split_fallback(args: &str) -> (&str, Option<&str>) {
    let mut depth = 0;
    for (i, c) in args.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return (&args[..i], Some(args[i + 1..].trim())),
            _ => {}
        }
    }
    (args, None)
}

impl Engine {
    fn anchor_length(&self, style: &ComputedStyle, text: &str) -> Option<Dim> {
        let cx = LengthContext::new(style.font_size, 16.0, self.viewport.0, self.viewport.1);
        rendrix_css::values::parse_length(text.trim(), &cx)
    }

    /// Apply anchor positioning to the current layout. See the module docs.
    pub(crate) fn apply_anchor_positioning(&mut self) {
        let Some(mut tree) = self.layout_tree.take() else { return };
        if !any_anchored(&tree) {
            self.layout_tree = Some(tree);
            return;
        }
        // 1. Sizes from `anchor-size()`: patch the box's style and lay out again.
        let g = measure(&tree, &self.layout_result);
        let mut resized = false;
        for &(id, parent) in &g.anchored {
            let Some(node) = find(&tree, id) else { continue };
            let style = node.style.clone();
            if !style.anchor_exprs.iter().any(|(s, _)| *s >= 4) {
                continue;
            }
            let cb = self.padding_box(parent, &g);
            let ctx = Ctx { style: &style, anchors: &g.anchors, cb, flip_x: false, flip_y: false };
            let mut patched = (*style).clone();
            for (slot, expr) in style.anchor_exprs.iter().filter(|(s, _)| *s >= 4) {
                let d = ctx.substitute(expr, *slot).and_then(|t| self.anchor_length(&style, &t)).map(|d| match d.resolve(if *slot == 4 { cb[2] } else { cb[3] }) {
                    Some(px) => Dim::Px(px.max(0.0)),
                    None => d,
                });
                let d = d.unwrap_or(Dim::Auto);
                if *slot == 4 {
                    patched.width = d;
                } else {
                    patched.height = d;
                }
            }
            if patched.width != style.width || patched.height != style.height {
                if let Some(n) = find_mut(&mut tree, id) {
                    n.style = Arc::new(patched);
                    resized = true;
                }
            }
        }
        if resized {
            self.layout_result = self.layout.layout(&tree, self.viewport, &mut Measurer(&self.text));
        }
        // 2. Positions, in tree order, so a box anchored to an anchored box sees its final place.
        let mut g = measure(&tree, &self.layout_result);
        for i in 0..g.anchored.len() {
            let (id, parent) = g.anchored[i];
            let Some(node) = find(&tree, id) else { continue };
            let style = node.style.clone();
            let Some(b) = self.layout_result.boxes.get(&id).copied() else { continue };
            let cb = self.padding_box(parent, &g);
            let Some(&page) = g.rects.get(&id) else { continue };
            let mut tries = vec![AnchorTry::default()];
            tries.extend(style.position_try.iter().copied());
            let mut chosen: Option<(f32, f32)> = None;
            let mut first: Option<(f32, f32)> = None;
            for t in &tries {
                let ctx = Ctx { style: &style, anchors: &g.anchors, cb, flip_x: t.flip_x, flip_y: t.flip_y };
                let Some(pos) = self.place(&ctx, t, (b.width, b.height), page) else { continue };
                first.get_or_insert(pos);
                let (vw, vh) = self.viewport;
                if pos.0 >= -0.5 && pos.1 >= -0.5 && pos.0 + b.width <= vw + 0.5 && pos.1 + b.height <= vh + 0.5 {
                    chosen = Some(pos);
                    break;
                }
            }
            let Some((x, y)) = chosen.or(first) else { continue };
            let (dx, dy) = (x - page[0], y - page[1]);
            if dx.abs() < 0.01 && dy.abs() < 0.01 {
                continue;
            }
            if let Some(bm) = self.layout_result.boxes.get_mut(&id) {
                bm.x += dx;
                bm.y += dy;
            }
            // Later anchors inside this box moved with it.
            let moved: Vec<u64> = {
                let mut v = Vec::new();
                fn ids(n: &LayoutNode, v: &mut Vec<u64>) {
                    v.push(n.id);
                    n.children.iter().for_each(|c| ids(c, v));
                }
                ids(node, &mut v);
                v
            };
            for m in moved {
                if let Some(r) = g.rects.get_mut(&m) {
                    r[0] += dx;
                    r[1] += dy;
                }
                if let Some(n) = find(node, m) {
                    for name in &n.style.anchor_name {
                        if let Some(r) = g.rects.get(&m) {
                            g.anchors.insert(name.clone(), *r);
                        }
                    }
                }
            }
        }
        self.layout_tree = Some(tree);
    }

    fn padding_box(&self, parent: u64, g: &Geometry) -> [f32; 4] {
        let r = g.rects.get(&parent).copied().unwrap_or([0.0, 0.0, self.viewport.0, self.viewport.1]);
        let b = self.layout_result.boxes.get(&parent).copied().unwrap_or_default();
        [r[0] + b.border[3], r[1] + b.border[0], (r[2] - b.border[1] - b.border[3]).max(0.0), (r[3] - b.border[0] - b.border[2]).max(0.0)]
    }

    /// The page position of an anchored box for one try, or `None` when nothing anchors it.
    fn place(&self, ctx: &Ctx, t: &AnchorTry, size: (f32, f32), page: [f32; 4]) -> Option<(f32, f32)> {
        let s = ctx.style;
        let cb = ctx.cb;
        let (w, h) = size;
        let margin = |i: usize| s.margin[i].resolve(cb[2]).unwrap_or(0.0);
        // Flipping an axis swaps its insets and margins.
        let slot_of = |i: u8| match i {
            0 | 2 if ctx.flip_y => 2 - i,
            1 | 3 if ctx.flip_x => 4 - i,
            i => i,
        };
        let mut inset: [Option<f32>; 4] = [None; 4];
        let mut anchored_axis = [false; 2];
        for i in 0..4u8 {
            let dst = slot_of(i) as usize;
            let v = if let Some((_, expr)) = s.anchor_exprs.iter().find(|(sl, _)| *sl == i) {
                let text = ctx.substitute(expr, dst as u8)?;
                let d = self.anchor_length(s, &text)?;
                if text != *expr {
                    anchored_axis[if dst == 0 || dst == 2 { 1 } else { 0 }] = true;
                }
                d.resolve(if dst == 0 || dst == 2 { cb[3] } else { cb[2] })
            } else {
                s.inset[i as usize].resolve(if i == 0 || i == 2 { cb[3] } else { cb[2] })
            };
            inset[dst] = v;
        }
        let m = |i: u8| margin(slot_of(i) as usize);
        let (mt, mr, mb, ml) = (m(0), m(1), m(2), m(3));
        let area = t.area.or(s.position_area).map(|(x, y)| {
            if t.area.is_some() {
                (x, y)
            } else {
                (if ctx.flip_x { region::flip(x) } else { x }, if ctx.flip_y { region::flip(y) } else { y })
            }
        });
        let anchor = ctx.anchor(None);
        let along = |r: u8, a0: f32, alen: f32, len: f32, m0: f32, m1: f32| match r {
            region::START => a0 - len - m1,
            region::END => a0 + alen + m0,
            region::SPAN_START => a0 + alen - len - m1,
            region::SPAN_END => a0 + m0,
            _ => a0 + (alen - len) / 2.0,
        };
        let x = if anchored_axis[0] {
            match (inset[3], inset[1]) {
                (Some(l), _) => cb[0] + l + ml,
                (None, Some(r)) => cb[0] + cb[2] - r - w - mr,
                _ => page[0],
            }
        } else if let (Some((ax, _)), Some(a)) = (area, anchor) {
            along(ax, a[0], a[2], w, ml, mr)
        } else {
            page[0]
        };
        let y = if anchored_axis[1] {
            match (inset[0], inset[2]) {
                (Some(t), _) => cb[1] + t + mt,
                (None, Some(bm)) => cb[1] + cb[3] - bm - h - mb,
                _ => page[1],
            }
        } else if let (Some((_, ay)), Some(a)) = (area, anchor) {
            along(ay, a[1], a[3], h, mt, mb)
        } else {
            page[1]
        };
        if !anchored_axis[0] && !anchored_axis[1] && (area.is_none() || anchor.is_none()) {
            return None;
        }
        Some((x, y))
    }
}
