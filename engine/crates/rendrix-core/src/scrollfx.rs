//! Scroll snapping and scroll-driven animation timelines.
//!
//! Snapping: a user scroll of a `scroll-snap-type` container marks it pending; once the input
//! has been quiet for [`SNAP_SETTLE`] seconds the container eases to the nearest snap
//! position its descendants' `scroll-snap-align` (with `scroll-margin` and the container's
//! `scroll-padding`) define. `proximity` only snaps when a position is near.
//!
//! Timelines: `animation-timeline: scroll()`, `view()` or a named `scroll-timeline` /
//! `view-timeline` turns the scroll position into the animation's progress, mapped through
//! `animation-range`.

use crate::Engine;
use rendrix_css::{AnimTimeline, AnimationSpec, ComputedStyle, Overflow, RangePoint};
use rendrix_dom::NodeId;
use std::borrow::Cow;

/// Seconds without scroll input before a snap container settles.
pub(crate) const SNAP_SETTLE: f64 = 0.15;

fn is_scroller(s: &ComputedStyle) -> bool {
    matches!(s.overflow_y, Overflow::Scroll | Overflow::Auto | Overflow::Hidden) || matches!(s.overflow_x, Overflow::Scroll | Overflow::Auto | Overflow::Hidden)
}

impl Engine {
    /// The nearest ancestor of `id` (not `id` itself) that scrolls, else the root scroller.
    fn nearest_scroller(&self, id: NodeId) -> Option<NodeId> {
        let mut cur = self.doc.parent(id);
        while let Some(n) = cur {
            if self.scrolls.iter().any(|s| s.node == n) && self.style_of(n).is_some_and(|s| is_scroller(&s)) {
                return Some(n);
            }
            cur = self.doc.parent(n);
        }
        self.root_scroller()
    }

    fn root_scroller(&self) -> Option<NodeId> {
        let root = self.layout_tree.as_ref()?.id as NodeId;
        self.scrolls.iter().find(|s| s.node == root).map(|s| s.node)
    }

    /// Note a user scroll of `id`, so a snap container settles once input stops.
    pub(crate) fn note_user_scroll(&mut self, id: NodeId) {
        if self.style_of(id).is_some_and(|s| s.scroll_snap_type.is_some()) {
            self.snap_pending.insert(id, self.now);
        }
    }

    /// When the next pending snap is due.
    pub(crate) fn snap_deadline(&self) -> Option<f64> {
        self.snap_pending.values().map(|t| t + SNAP_SETTLE).reduce(f64::min)
    }

    /// Settle snap containers whose input went quiet. True while any is still pending.
    pub(crate) fn tick_snap(&mut self, now: f64) -> bool {
        if self.snap_pending.is_empty() {
            return false;
        }
        let due: Vec<NodeId> = self.snap_pending.iter().filter(|(_, t)| now - **t >= SNAP_SETTLE).map(|(id, _)| *id).collect();
        for id in due {
            self.snap_pending.remove(&id);
            if let Some((x, y)) = self.snap_target(id) {
                self.smooth_scroll_to(id, x, y);
            }
        }
        !self.snap_pending.is_empty()
    }

    /// The snap position `id` should settle at from where it is now, if any.
    pub fn snap_target(&self, id: NodeId) -> Option<(f32, f32)> {
        let style = self.style_of(id)?;
        let (axis, mandatory) = style.scroll_snap_type?;
        let info = *self.scrolls.iter().find(|s| s.node == id)?;
        let port = info.rect;
        let pad = [
            style.scroll_padding[0].resolve(port[3]).unwrap_or(0.0),
            style.scroll_padding[1].resolve(port[2]).unwrap_or(0.0),
            style.scroll_padding[2].resolve(port[3]).unwrap_or(0.0),
            style.scroll_padding[3].resolve(port[2]).unwrap_or(0.0),
        ];
        let (cx, cy) = self.get_scroll(id);
        let mut best: [Option<f32>; 2] = [None, None];
        for n in self.doc.depth_first(id) {
            if n == id || self.doc.element(n).is_none() {
                continue;
            }
            let Some(s) = self.style_of(n) else { continue };
            if s.scroll_snap_align == (0, 0) || self.nearest_scroller(n) != Some(id) {
                continue;
            }
            let Some(r) = self.rects.get(&n).copied() else { continue };
            let m = s.scroll_margin;
            // The box's offset in the scroller's content, so positions do not depend on the
            // current scroll.
            let (ox, oy) = (r[0] - port[0] + cx, r[1] - port[1] + cy);
            let place = |align: u8, start: f32, len: f32, m0: f32, m1: f32, p0: f32, p1: f32, view: f32| match align {
                1 => Some(start - m0 - p0),
                2 => Some(start + len / 2.0 - (p0 + (view - p0 - p1) / 2.0)),
                3 => Some(start + len + m1 - (view - p1)),
                _ => None,
            };
            let candidates = [
                (axis & 1 != 0).then(|| place(s.scroll_snap_align.1, ox, r[2], m[3], m[1], pad[3], pad[1], port[2])).flatten(),
                (axis & 2 != 0).then(|| place(s.scroll_snap_align.0, oy, r[3], m[0], m[2], pad[0], pad[2], port[3])).flatten(),
            ];
            for (i, c) in candidates.into_iter().enumerate() {
                let Some(c) = c else { continue };
                let max = if i == 0 { info.max_x } else { info.max_y };
                let c = c.clamp(0.0, max);
                let cur = if i == 0 { cx } else { cy };
                if best[i].is_none_or(|b| (c - cur).abs() < (b - cur).abs()) {
                    best[i] = Some(c);
                }
            }
        }
        // `proximity` leaves the scroll alone unless a snap position is within a third of the view.
        let near = |b: Option<f32>, cur: f32, view: f32| b.filter(|t| mandatory || (t - cur).abs() <= view / 3.0);
        let x = near(best[0], cx, port[2]);
        let y = near(best[1], cy, port[3]);
        if x.is_none() && y.is_none() {
            return None;
        }
        Some((x.unwrap_or(cx), y.unwrap_or(cy)))
    }

    /// The timeline animation `index` of `id` follows, `None` for the document timeline.
    fn timeline_of(style: &ComputedStyle, index: usize) -> Option<&AnimTimeline> {
        if style.animation_timeline.is_empty() {
            return None;
        }
        let t = &style.animation_timeline[index % style.animation_timeline.len()];
        (*t != AnimTimeline::Auto).then_some(t)
    }

    /// True when animation `index` of a box with `style` is driven by scrolling.
    pub(crate) fn scroll_driven(style: &ComputedStyle, index: usize) -> bool {
        Self::timeline_of(style, index).is_some()
    }

    /// The spec and elapsed time to sample animation `index` of `id` at. On the document
    /// timeline that is the time since it started; on a scroll timeline the progress maps to
    /// the matching point of one active duration. `None` when an inactive timeline leaves the
    /// animation without effect.
    pub(crate) fn animation_time<'a>(&self, id: NodeId, style: &ComputedStyle, spec: &'a AnimationSpec, index: usize, elapsed: f32) -> Option<(Cow<'a, AnimationSpec>, f32)> {
        let Some(timeline) = Self::timeline_of(style, index) else { return Some((Cow::Borrowed(spec), elapsed)) };
        let range = if style.animation_range.is_empty() { (RangePoint::START, RangePoint::END) } else { style.animation_range[index % style.animation_range.len()] };
        let p = self.timeline_progress(id, timeline, range)?;
        let mut s = spec.clone();
        if s.duration <= 0.0 {
            s.duration = 1.0;
        }
        if !s.iterations.is_finite() {
            s.iterations = 1.0;
        }
        s.delay = 0.0;
        let active = s.duration * s.iterations;
        // The end of a scroll range is inclusive: hold the last frame there instead of
        // dropping to the after phase.
        let p = if (0.0..=1.0).contains(&p) { p.min(1.0 - 1e-5) } else { p };
        Some((Cow::Owned(s), p * active))
    }

    /// Progress (0 at the range start, 1 at its end, beyond outside it) of a scroll-driven
    /// timeline for element `id`.
    fn timeline_progress(&self, id: NodeId, timeline: &AnimTimeline, range: (RangePoint, RangePoint)) -> Option<f32> {
        match timeline {
            AnimTimeline::Auto => None,
            AnimTimeline::None => None,
            AnimTimeline::Scroll { source, axis } => {
                let scroller = match source {
                    1 => self.root_scroller()?,
                    2 => id,
                    _ => self.nearest_scroller(id)?,
                };
                self.scroll_progress(scroller, *axis, range)
            }
            AnimTimeline::View { axis, inset } => self.view_progress(id, *axis, *inset, range),
            AnimTimeline::Named(name) => {
                // The element and its ancestors first, then any element (`timeline-scope`).
                let mut cur = Some(id);
                let mut owner = None;
                while let Some(n) = cur {
                    if let Some(s) = self.style_of(n) {
                        if let Some(t) = Self::named_timeline(&s, name) {
                            owner = Some((n, t));
                            break;
                        }
                    }
                    cur = self.doc.parent(n);
                }
                if owner.is_none() {
                    owner = self.styles.iter().enumerate().find_map(|(n, s)| s.as_ref().and_then(|s| Self::named_timeline(s, name)).map(|t| (n as NodeId, t)));
                }
                let (n, (view, axis)) = owner?;
                if view {
                    self.view_progress(n, axis, [rendrix_css::Dim::Px(0.0); 2], range)
                } else {
                    self.scroll_progress(n, axis, range)
                }
            }
        }
    }

    /// `(is_view_timeline, axis)` when `s` declares timeline `name`.
    fn named_timeline(s: &ComputedStyle, name: &str) -> Option<(bool, u8)> {
        if let Some((_, a)) = s.scroll_timeline.iter().find(|(n, _)| n == name) {
            return Some((false, *a));
        }
        s.view_timeline.iter().find(|(n, _)| n == name).map(|(_, a)| (true, *a))
    }

    /// Axis 0 block / 3 y is vertical (horizontal writing modes only).
    fn vertical_axis(axis: u8) -> bool {
        axis == 0 || axis == 3
    }

    fn scroll_progress(&self, scroller: NodeId, axis: u8, range: (RangePoint, RangePoint)) -> Option<f32> {
        let info = self.scrolls.iter().find(|s| s.node == scroller)?;
        let (x, y) = self.get_scroll(scroller);
        let (off, max) = if Self::vertical_axis(axis) { (y, info.max_y) } else { (x, info.max_x) };
        if max <= 0.0 {
            return None;
        }
        let at = |p: RangePoint| p.offset.resolve(max).unwrap_or(0.0);
        let (a, b) = (at(range.0), at(range.1));
        if (b - a).abs() < 1e-3 {
            return None;
        }
        Some((off - a) / (b - a))
    }

    fn view_progress(&self, subject: NodeId, axis: u8, inset: [rendrix_css::Dim; 2], range: (RangePoint, RangePoint)) -> Option<f32> {
        let scroller = self.nearest_scroller(subject)?;
        let info = self.scrolls.iter().find(|s| s.node == scroller)?;
        let r = *self.rects.get(&subject)?;
        let v = Self::vertical_axis(axis);
        let (port0, port_len) = if v { (info.rect[1], info.rect[3]) } else { (info.rect[0], info.rect[2]) };
        let i0 = inset[0].resolve(port_len).unwrap_or(0.0);
        let i1 = inset[1].resolve(port_len).unwrap_or(0.0);
        let (port0, view) = (port0 + i0, (port_len - i0 - i1).max(1.0));
        let (start, len) = if v { (r[1], r[3]) } else { (r[0], r[2]) };
        // Distance scrolled past the moment the subject's start edge enters the view.
        let d = port0 + view - start;
        let named = |n: u8| -> (f32, f32) {
            let (lo, hi) = (len.min(view), len.max(view));
            match n {
                2 => (lo, hi),
                3 => (0.0, lo),
                4 => (hi, view + len),
                5 => (0.0, len),
                6 => (view, view + len),
                _ => (0.0, view + len),
            }
        };
        let at = |p: RangePoint| {
            let (a, b) = named(p.name);
            a + p.offset.resolve(b - a).unwrap_or(0.0)
        };
        let (a, b) = (at(range.0), at(range.1));
        if (b - a).abs() < 1e-3 {
            return None;
        }
        Some((d - a) / (b - a))
    }
}
