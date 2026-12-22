//! Motion that can advance without the page's thread.
//!
//! While painting, the engine notes every element whose `transform` or `opacity` a transition or
//! a keyframe animation drives, and which display items carry the two values. Whoever presents
//! the display list can then bring those items to a later moment with [`Motion::apply`], using
//! the same sampling a repaint would use, while scripts keep the page's own thread busy.
//!
//! Only what the list already holds can move. Content a repaint would have culled because it was
//! outside the viewport shows up with the next repaint, and motion that changes anything else
//! (layout, colours, custom properties) or follows a scroll position waits for it too.

use crate::style::{sample_motion, ActiveTransition};
use crate::Engine;
use rendrix_css::animation::{mat_mul, transform_matrix, Matrix};
use rendrix_css::parser::Keyframes;
use rendrix_css::{AnimationSpec, ComputedStyle, StyleContext};
use rendrix_dom::NodeId;
use rendrix_gfx::Item;
use std::sync::Arc;

/// The running motion of one element and where a display list shows it.
pub struct Motion {
    base: Arc<ComputedStyle>,
    parent: Option<Arc<ComputedStyle>>,
    context: StyleContext,
    transitions: Vec<ActiveTransition>,
    animations: Vec<(Arc<Keyframes>, AnimationSpec, f64)>,
    /// Position and size of the box its transform applies to.
    pub(crate) rect: [f32; 4],
    /// The `PushTransform` holding its transform and the `PushLayer` holding its opacity.
    pub(crate) transform: Option<usize>,
    pub(crate) layer: Option<usize>,
}

/// What a frame's motion drives, before it is known which items show it.
pub(crate) struct Moving {
    pub motion: Motion,
    pub transform: bool,
    pub opacity: bool,
}

/// A 2D transform about its origin, for a box at `rect` in the coordinates it is painted in.
pub(crate) fn box_transform(style: &ComputedStyle, [x, y, w, h]: [f32; 4]) -> Matrix {
    let m = transform_matrix(&style.full_transform(), style.transform_origin, w, h);
    mat_mul(mat_mul([1.0, 0.0, 0.0, 1.0, x, y], m), [1.0, 0.0, 0.0, 1.0, -x, -y])
}

impl Motion {
    /// Move this element's items to engine time `now`.
    pub fn apply(&self, items: &mut [Item], now: f64) {
        let default = ComputedStyle::default();
        let animations = self.animations.iter().map(|(k, s, start)| (&**k, std::borrow::Cow::Borrowed(s), (now - start) as f32));
        let style = sample_motion(&self.base, self.parent.as_deref().unwrap_or(&default), &self.context, &self.transitions, animations, now);
        if let Some(Item::PushTransform(m)) = self.transform.and_then(|i| items.get_mut(i)) {
            if !style.full_transform().iter().any(|o| o.is_3d()) {
                *m = box_transform(&style, self.rect);
            }
        }
        if let Some(Item::PushLayer(l)) = self.layer.and_then(|i| items.get_mut(i)) {
            l.opacity = style.opacity;
        }
    }

    /// When nothing moves any more; infinite for an endless animation.
    pub fn ends(&self) -> f64 {
        let transitions = self.transitions.iter().map(|t| t.start + (t.delay + t.duration) as f64);
        let animations = self.animations.iter().map(|(_, s, start)| start + s.delay as f64 + s.duration as f64 * s.iterations as f64);
        transitions.chain(animations).fold(f64::NEG_INFINITY, f64::max)
    }
}

impl Engine {
    /// The compositable motion of an element at the current time.
    pub(crate) fn moving(&self, id: NodeId) -> Option<Moving> {
        let state = self.anim.get(&id)?;
        let base = self.styles.get(id as usize)?.clone()?;
        let (mut transform, mut opacity) = (false, false);
        let mut note = |prop: &str| match prop {
            "transform" | "translate" | "rotate" | "scale" => transform = true,
            "opacity" => opacity = true,
            _ => {}
        };
        for t in &state.transitions {
            note(t.prop);
        }
        let mut animations = Vec::with_capacity(state.animations.len());
        for a in &state.animations {
            let (Some(kf), Some(spec)) = (self.rules.keyframes.get(&a.name), base.animations.get(a.spec_index)) else { continue };
            let mut names = kf.frames.iter().flat_map(|f| &f.1).map(|d| d.name.as_str());
            if Engine::scroll_driven(&base, a.spec_index) || names.clone().any(|n| n.starts_with("--")) {
                return None;
            }
            if !a.finished && self.now - a.start >= spec.delay as f64 {
                names.by_ref().for_each(&mut note);
            }
            animations.push((kf.clone(), spec.clone(), a.start));
        }
        if !transform && !opacity {
            return None;
        }
        let motion = Motion {
            base,
            parent: self.doc.parent(id).and_then(|p| self.styles.get(p as usize)?.clone()),
            context: self.motion_context(id),
            transitions: state.transitions.clone(),
            animations,
            rect: [0.0; 4],
            transform: None,
            layer: None,
        };
        Some(Moving { motion, transform, opacity })
    }
}
