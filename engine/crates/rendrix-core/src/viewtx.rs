//! View transitions (`document.startViewTransition`).
//!
//! Capture keeps the last painted display list, split into the root and one piece per
//! element with a `view-transition-name`. While the update runs, the old frame is shown on
//! top of everything. Once the transition starts, the old root fades out over the new page
//! and each named element moves and resizes from its old box to its new one: the new
//! element is painted under a transform that eases into place, and its old picture rides
//! the same path while fading out.

use crate::Engine;
use rendrix_css::animation::Matrix;
use rendrix_gfx::{DisplayList, Fill, Item, LayerInfo, RectItem};
use std::collections::HashMap;

/// Default duration of a view transition, in seconds (as browsers use).
pub(crate) const VIEW_TRANSITION: f64 = 0.25;

/// One painted element with a `view-transition-name`: its name, border box and the range of
/// display items it painted.
#[derive(Debug, Clone)]
pub(crate) struct NamedRange {
    pub name: String,
    pub rect: [f32; 4],
    pub start: usize,
    pub end: usize,
}

pub(crate) struct ViewTransition {
    pub id: u32,
    pub old: std::sync::Arc<DisplayList>,
    pub named: Vec<NamedRange>,
    /// When the animation started; `None` while the update callback runs (old frame held).
    pub start: Option<f64>,
    pub duration: f64,
    /// New boxes of named elements, from the latest paint.
    pub new_rects: HashMap<String, [f32; 4]>,
}

fn ease(t: f32) -> f32 {
    // `ease`, close enough: smoothstep.
    t * t * (3.0 - 2.0 * t)
}

fn lerp_rect(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t]
}

/// The affine map taking rect `from` onto rect `to`.
fn rect_map(from: [f32; 4], to: [f32; 4]) -> Matrix {
    let sx = if from[2] > 0.0 { to[2] / from[2] } else { 1.0 };
    let sy = if from[3] > 0.0 { to[3] / from[3] } else { 1.0 };
    [sx, 0.0, 0.0, sy, to[0] - from[0] * sx, to[1] - from[1] * sy]
}

impl Engine {
    /// Capture the current frame for a view transition. Returns the transition's id.
    pub fn capture_view_transition(&mut self) -> u32 {
        self.ensure_layout();
        self.vt_counter += 1;
        let id = self.vt_counter;
        self.view_transition = Some(ViewTransition {
            id,
            old: self.display.clone(),
            named: self.vt_ranges.clone(),
            start: None,
            duration: VIEW_TRANSITION,
            new_rects: HashMap::new(),
        });
        self.force_repaint = true;
        id
    }

    /// Start animating a captured transition (the update is done). Returns its duration in
    /// seconds, 0 when there is no such transition.
    pub fn start_view_transition(&mut self, id: u32) -> f64 {
        let now = self.now;
        match self.view_transition.as_mut() {
            Some(vt) if vt.id == id => {
                vt.start = Some(now);
                self.force_repaint = true;
                vt.duration
            }
            _ => 0.0,
        }
    }

    /// Finish (or skip) a transition.
    pub fn end_view_transition(&mut self, id: u32) {
        if self.view_transition.as_ref().is_some_and(|vt| vt.id == id) {
            self.view_transition = None;
            self.force_repaint = true;
        }
    }

    /// True while a transition is captured or running; ends one whose time is up.
    pub(crate) fn tick_view_transition(&mut self, now: f64) -> bool {
        let Some(vt) = &self.view_transition else { return false };
        if vt.start.is_some_and(|s| now - s >= vt.duration) {
            self.view_transition = None;
            self.force_repaint = true;
            return true;
        }
        true
    }

    /// Eased progress of the running transition (0 while capturing).
    pub(crate) fn view_transition_progress(&self) -> Option<f32> {
        let vt = self.view_transition.as_ref()?;
        Some(match vt.start {
            Some(s) => ease((((self.now - s) / vt.duration) as f32).clamp(0.0, 1.0)),
            None => 0.0,
        })
    }

    /// The transform that eases a named element from its old box into `new_rect`.
    pub(crate) fn view_transition_transform(&self, name: &str, new_rect: [f32; 4]) -> Option<Matrix> {
        let vt = self.view_transition.as_ref()?;
        let old = vt.named.iter().find(|n| n.name == name)?;
        let t = self.view_transition_progress()?;
        let cur = lerp_rect(old.rect, new_rect, t);
        Some(rect_map(new_rect, cur))
    }

    /// Composite the old frame over the freshly painted one.
    pub(crate) fn paint_view_transition(&mut self, list: &mut DisplayList, named_now: &[NamedRange]) {
        let Some(t) = self.view_transition_progress() else { return };
        let Some(vt) = self.view_transition.as_mut() else { return };
        vt.new_rects = named_now.iter().map(|n| (n.name.clone(), n.rect)).collect();
        let fade = 1.0 - t;
        if fade <= 0.001 {
            return;
        }
        let screen = [0.0, 0.0, list.width, list.height];
        let skip = |i: usize| vt.named.iter().any(|n| i >= n.start && i < n.end);
        // The old root: everything but the named elements, on its own background.
        list.push(Item::PushLayer(LayerInfo { rect: screen, opacity: fade, isolate: true, ..Default::default() }));
        list.push(Item::Rect(RectItem { rect: screen, radii: [0.0; 4], fill: Fill::Solid(vt.old.background), border: None }));
        for (i, item) in vt.old.items.iter().enumerate() {
            if !skip(i) {
                list.push(item.clone());
            }
        }
        list.push(Item::PopLayer);
        // Each named element's old picture, moving with its group toward the new box.
        for n in &vt.named {
            // Nested named ranges are drawn by their own entry.
            let to = vt.new_rects.get(&n.name).copied().unwrap_or(n.rect);
            let cur = lerp_rect(n.rect, to, t);
            list.push(Item::PushLayer(LayerInfo { rect: screen, opacity: fade, isolate: true, ..Default::default() }));
            list.push(Item::PushTransform(rect_map(n.rect, cur)));
            for (i, item) in vt.old.items[n.start..n.end].iter().enumerate() {
                let i = i + n.start;
                if vt.named.iter().any(|o| o.start > n.start && o.end <= n.end && i >= o.start && i < o.end) {
                    continue;
                }
                list.push(item.clone());
            }
            list.push(Item::PopTransform);
            list.push(Item::PopLayer);
        }
    }
}
