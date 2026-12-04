//! `<input type="range">` value model: bounds, step matching and sanitisation.
//!
//! The raw form value is sanitised on read, so the order in which `value`, `min`, `max` and
//! `step` attributes are applied does not matter.

use crate::{Document, NodeId};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangeState {
    pub min: f64,
    pub max: f64,
    /// `None` for `step="any"`.
    pub step: Option<f64>,
    /// The origin steps are counted from: `min`, else the `value` attribute, else 0.
    pub step_base: f64,
    pub value: f64,
}

fn number(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Decimal places needed to write `v` (capped), used to hide binary rounding noise.
fn decimals(v: f64) -> usize {
    (0..12).find(|d| {
        let k = v * 10f64.powi(*d as i32);
        (k - k.round()).abs() < 1e-7 * k.abs().max(1.0)
    })
    .unwrap_or(12)
}

impl RangeState {
    /// Clamp to the bounds and snap to the nearest step.
    pub fn sanitize(&self, v: f64) -> f64 {
        let max = self.max.max(self.min);
        let v = v.clamp(self.min, max);
        let Some(step) = self.step else { return v };
        let n = (v - self.step_base) / step;
        // Ties round towards positive infinity, as browsers do.
        let mut out = self.step_base + (n + 0.5).floor() * step;
        if out > max + step * 1e-9 {
            out -= step;
        }
        if out < self.min - step * 1e-9 {
            out += step;
        }
        if out > max + step * 1e-9 {
            return v; // no step value inside the bounds
        }
        let places = decimals(step).max(decimals(self.step_base));
        let k = 10f64.powi(places as i32);
        (out * k).round() / k
    }

    /// Position of the value along the track, 0..=1.
    pub fn fraction(&self) -> f64 {
        if self.max <= self.min {
            0.0
        } else {
            ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
        }
    }

    /// Distance moved by one arrow key press.
    pub fn arrow_step(&self) -> f64 {
        self.step.unwrap_or((self.max - self.min).max(0.0) / 100.0)
    }

    /// Distance moved by PageUp / PageDown.
    pub fn page_step(&self) -> f64 {
        self.arrow_step().max((self.max - self.min).max(0.0) / 10.0)
    }
}

pub(crate) fn format_value(v: f64) -> String {
    let v = if v == 0.0 { 0.0 } else { v }; // no "-0"
    format!("{v}")
}

impl Document {
    pub fn is_range_input(&self, id: NodeId) -> bool {
        self.tag(id) == Some("input") && self.get_attr(id, "type").is_some_and(|t| t.eq_ignore_ascii_case("range"))
    }

    /// Bounds and sanitised value of a range input.
    pub fn range_state(&self, id: NodeId) -> Option<RangeState> {
        if !self.is_range_input(id) {
            return None;
        }
        let attr = |n: &str| self.get_attr(id, n).and_then(number);
        let min = attr("min").unwrap_or(0.0);
        let max = attr("max").unwrap_or(100.0);
        let step = match self.get_attr(id, "step") {
            Some(s) if s.trim().eq_ignore_ascii_case("any") => None,
            s => Some(s.and_then(number).filter(|v| *v > 0.0).unwrap_or(1.0)),
        };
        let step_base = attr("min").or_else(|| attr("value")).unwrap_or(0.0);
        let mut state = RangeState { min, max, step, step_base, value: 0.0 };
        let raw = number(&self.form_value(id)).unwrap_or(if max < min { min } else { min + (max - min) / 2.0 });
        state.value = state.sanitize(raw);
        Some(state)
    }

    /// Set a range input's value (sanitised). Returns whether the visible value changed.
    pub fn set_range_value(&mut self, id: NodeId, v: f64) -> bool {
        let Some(state) = self.range_state(id) else { return false };
        let next = state.sanitize(v);
        if next == state.value {
            return false;
        }
        self.set_form_value(id, &format_value(next));
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::Document;

    fn value(attrs: &str) -> String {
        let d = Document::parse(&format!(r#"<input id="r" type="range" {attrs}>"#));
        d.value(d.get_element_by_id("r").unwrap())
    }

    #[test]
    fn values_are_sanitised() {
        assert_eq!(value(""), "50");
        assert_eq!(value(r#"min="10" max="20""#), "15");
        assert_eq!(value(r#"value="500""#), "100");
        assert_eq!(value(r#"value="-4""#), "0");
        assert_eq!(value(r#"value="junk""#), "50");
        assert_eq!(value(r#"value="500" max="1000""#), "500", "attribute order is irrelevant");
        assert_eq!(value(r#"step="10" value="25""#), "25", "the value attribute is the step base without min");
        assert_eq!(value(r#"min="0" step="10" value="25""#), "30");
        assert_eq!(value(r#"min="0" max="1" step="0.1" value="0.3000001""#), "0.3");
        assert_eq!(value(r#"min="0" max="10" step="3" value="10""#), "9");
        assert_eq!(value(r#"max="1" step="any" value="0.1234""#), "0.1234");
        assert_eq!(value(r#"min="5" max="1""#), "5");
    }

    #[test]
    fn setting_reports_visible_changes() {
        let mut d = Document::parse(r#"<input id="r" type="range" step="5">"#);
        let r = d.get_element_by_id("r").unwrap();
        assert!(!d.set_range_value(r, 51.0), "snaps back to 50");
        assert!(d.set_range_value(r, 53.0));
        assert_eq!(d.value(r), "55");
    }
}
