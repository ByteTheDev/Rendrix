//! Typed custom properties (`@property`), `attr()` and `light-dark()` substitution.
//!
//! Registered custom properties compute to an absolute value of their syntax (`2em` becomes
//! `32px` for a `<length>`), so descendants inherit the same value and animations can
//! interpolate them. Untyped (`*`) and unregistered properties stay token strings.

use crate::color::Color;
use crate::parser::PropertyRule;
use crate::values::{math_angle, math_number, parse_length, split_commas, split_number, Dim, LengthContext};

/// A computed value of a registered custom property.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Typed {
    Number(f32),
    Length(Dim),
    /// Radians.
    Angle(f32),
    /// Seconds.
    Time(f32),
    Color(Color),
}

impl Typed {
    pub fn to_css(self) -> String {
        let n = |v: f32| {
            let r = (v * 10000.0).round() / 10000.0;
            if r == r.trunc() { format!("{}", r as i64) } else { format!("{r}") }
        };
        match self {
            Typed::Number(v) => n(v),
            Typed::Length(Dim::Px(v)) => format!("{}px", n(v)),
            Typed::Length(Dim::Percent(p)) => format!("{}%", n(p)),
            Typed::Length(Dim::Calc(p, v)) => format!("calc({}% + {}px)", n(p), n(v)),
            Typed::Length(_) => "0px".into(),
            Typed::Angle(r) => format!("{}deg", n(r.to_degrees())),
            Typed::Time(s) => format!("{}s", n(s)),
            Typed::Color(c) => {
                let b = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
                format!("rgba({}, {}, {}, {})", b(c.r), b(c.g), b(c.b), n(c.a))
            }
        }
    }

    /// Interpolate two values of the same type; `None` when they do not interpolate.
    pub fn lerp(self, other: Typed, t: f32) -> Option<Typed> {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Some(match (self, other) {
            (Typed::Number(a), Typed::Number(b)) => Typed::Number(l(a, b)),
            (Typed::Angle(a), Typed::Angle(b)) => Typed::Angle(l(a, b)),
            (Typed::Time(a), Typed::Time(b)) => Typed::Time(l(a, b)),
            (Typed::Color(a), Typed::Color(b)) => Typed::Color(a.lerp(b, t)),
            (Typed::Length(a), Typed::Length(b)) => {
                let lin = |d: Dim| match d {
                    Dim::Px(v) => Some((0.0, v)),
                    Dim::Percent(p) => Some((p, 0.0)),
                    Dim::Calc(p, v) => Some((p, v)),
                    _ => None,
                };
                let ((ap, av), (bp, bv)) = (lin(a)?, lin(b)?);
                let (p, v) = (l(ap, bp), l(av, bv));
                Typed::Length(match (a, b) {
                    (Dim::Px(_), Dim::Px(_)) => Dim::Px(v),
                    (Dim::Percent(_), Dim::Percent(_)) => Dim::Percent(p),
                    _ => Dim::Calc(p, v),
                })
            }
            _ => return None,
        })
    }
}

/// Parse `v` against a registered `syntax` such as `<angle>`, `<length> | auto` or `<color>`.
/// Returns `None` for `*`, keyword alternatives and values that do not match a typed component.
pub fn parse_typed(syntax: &str, v: &str, cx: &LengthContext, current: Color) -> Option<Typed> {
    let v = v.trim();
    for alt in syntax.split('|') {
        let alt = alt.trim().trim_end_matches(['+', '#']);
        let got = match alt {
            "<number>" => number(v, cx).map(Typed::Number),
            "<integer>" => number(v, cx).map(|n| Typed::Number(n.round())),
            "<length>" => match parse_length(v, cx) {
                Some(Dim::Px(p)) => Some(Typed::Length(Dim::Px(p))),
                _ => None,
            },
            "<percentage>" => match parse_length(v, cx) {
                Some(Dim::Percent(p)) => Some(Typed::Length(Dim::Percent(p))),
                _ => None,
            },
            "<length-percentage>" => match parse_length(v, cx) {
                Some(d @ (Dim::Px(_) | Dim::Percent(_) | Dim::Calc(..))) => Some(Typed::Length(d)),
                _ => None,
            },
            "<angle>" => angle(v, cx).map(Typed::Angle),
            "<time>" => time(v).map(Typed::Time),
            "<color>" => Color::parse(v, current).map(Typed::Color),
            _ => None,
        };
        if got.is_some() {
            return got;
        }
    }
    None
}

/// True when `v` is acceptable for `syntax` (typed values, or a listed `ident` keyword).
pub fn matches_syntax(syntax: &str, v: &str, cx: &LengthContext, current: Color) -> bool {
    let s = syntax.trim();
    if s == "*" || parse_typed(s, v, cx, current).is_some() {
        return true;
    }
    let v = v.trim();
    s.split('|').map(str::trim).any(|alt| match alt {
        "<custom-ident>" | "<string>" | "<url>" | "<image>" | "<transform-function>" | "<transform-list>" => true,
        a if !a.starts_with('<') => a.eq_ignore_ascii_case(v),
        _ => false,
    })
}

fn number(v: &str, cx: &LengthContext) -> Option<f32> {
    if let Some(n) = math_number(v, cx) {
        return Some(n);
    }
    match split_number(v)? {
        (n, u) if u.is_empty() => Some(n),
        _ => None,
    }
}

fn angle(v: &str, cx: &LengthContext) -> Option<f32> {
    if let Some(a) = math_angle(v, cx) {
        return Some(a);
    }
    let (n, u) = split_number(v)?;
    Some(match u.as_str() {
        "deg" => n.to_radians(),
        "rad" => n,
        "grad" => n * std::f32::consts::PI / 200.0,
        "turn" => n * std::f32::consts::TAU,
        "" if n == 0.0 => 0.0,
        _ => return None,
    })
}

fn time(v: &str) -> Option<f32> {
    let (n, u) = split_number(v)?;
    match u.as_str() {
        "s" => Some(n),
        "ms" => Some(n / 1000.0),
        _ => None,
    }
}

/// The computed value of a registered property: typed values normalised (`2em` → `32px`),
/// other matching values kept as written. `None` when the value does not match the syntax.
pub fn compute_registered(rule: &PropertyRule, v: &str, cx: &LengthContext, current: Color) -> Option<String> {
    if rule.syntax.trim() == "*" {
        return Some(v.to_string());
    }
    if let Some(t) = parse_typed(&rule.syntax, v, cx, current) {
        return Some(t.to_css());
    }
    matches_syntax(&rule.syntax, v, cx, current).then(|| v.trim().to_string())
}

/// Find the end (index of the matching `)`) of a function whose `(` is at `open`.
fn close_paren(s: &str, open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    for (i, c) in s[open..].char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Index of the next call of `name(` in `s` from `from`, not preceded by an identifier character.
fn find_call(s: &str, name: &str, from: usize) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    let pat = format!("{name}(");
    let mut at = from;
    while let Some(p) = lower[at..].find(&pat) {
        let i = at + p;
        let prev = lower[..i].chars().next_back();
        if !prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Some(i);
        }
        at = i + pat.len();
    }
    None
}

/// Replace every `light-dark(<light>, <dark>)` with the side for the element's colour scheme.
pub fn substitute_light_dark(v: &str, dark: bool) -> Option<String> {
    let mut out = v.to_string();
    let mut guard = 0;
    while let Some(i) = find_call(&out, "light-dark", 0) {
        guard += 1;
        if guard > 64 {
            return None;
        }
        let open = i + "light-dark".len();
        let close = close_paren(&out, open)?;
        let args = split_commas(&out[open + 1..close]);
        if args.len() != 2 {
            return None;
        }
        let pick = if dark { &args[1] } else { &args[0] };
        out = format!("{}{}{}", &out[..i], pick, &out[close + 1..]);
    }
    Some(out)
}

/// Replace the `AccentColor` and `AccentColorText` system colours.
pub fn substitute_accent(v: &str, accent: Color) -> String {
    let text = if accent.contrast(Color::WHITE) >= accent.contrast(Color::BLACK) { Color::WHITE } else { Color::BLACK };
    let mut out = v.to_string();
    for (name, c) in [("accentcolortext", text), ("accentcolor", accent)] {
        while let Some(i) = out.to_ascii_lowercase().find(name) {
            out = format!("{}{}{}", &out[..i], Typed::Color(c).to_css(), &out[i + name.len()..]);
        }
    }
    out
}

const ATTR_UNITS: &[&str] = &[
    "px", "em", "rem", "ex", "ch", "vw", "vh", "vmin", "vmax", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax", "cm", "mm", "q", "in", "pt",
    "pc", "%", "deg", "rad", "grad", "turn", "s", "ms", "fr", "x", "dppx",
];

/// Replace `attr(<name> <type>?, <fallback>?)` using `get` to read the element's attributes.
///
/// Types: none or `string` quote the value as a string; `raw-string`, `ident`, `type(<…>)` and
/// the legacy `number`/`integer`/`length`/`angle`/`color` insert it as written; a unit (`px`,
/// `%`, `deg`, `s`…) appends the unit to a numeric value; `url` wraps it in `url()`. A missing
/// or unusable attribute uses the fallback; with no fallback the declaration is invalid (a
/// string type falls back to the empty string, as `content: attr()` always has).
pub fn substitute_attr(v: &str, get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = v.to_string();
    let mut from = 0;
    let mut guard = 0;
    while let Some(i) = find_call(&out, "attr", from) {
        guard += 1;
        if guard > 64 {
            return None;
        }
        let open = i + 4;
        let close = close_paren(&out, open)?;
        let inner = &out[open + 1..close];
        let (spec, fallback) = match crate::selector::split_top_level(inner, ',').as_slice() {
            [] => return None,
            [s] => (s.trim().to_string(), None),
            [s, rest @ ..] => (s.trim().to_string(), Some(rest.join(",").trim().to_string())),
        };
        let mut words = crate::values::split_ws(&spec).into_iter();
        let name = words.next()?.rsplit('|').next()?.to_string();
        let ty = words.next().map(|t| t.to_ascii_lowercase()).unwrap_or_else(|| "string".into());
        let raw = get(&name);
        let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        let typed: Option<String> = raw.as_deref().and_then(|r| {
            let r = r.trim();
            match ty.as_str() {
                "string" => Some(quote(r)),
                "url" => Some(format!("url({})", quote(r))),
                "raw-string" | "ident" | "color" | "length" | "angle" | "time" | "frequency" | "flex" => (!r.is_empty()).then(|| r.to_string()),
                "number" | "integer" => r.parse::<f32>().ok().map(|_| r.to_string()),
                t if t.starts_with("type(") => (!r.is_empty()).then(|| r.to_string()),
                u if ATTR_UNITS.contains(&u) => r.parse::<f32>().ok().map(|n| format!("{n}{u}")),
                _ => None,
            }
        });
        let rep = match (typed, fallback) {
            (Some(t), _) => t,
            (None, Some(f)) => f,
            (None, None) if ty == "string" => "\"\"".to_string(),
            (None, None) => return None,
        };
        out = format!("{}{}{}", &out[..i], rep, &out[close + 1..]);
        from = i + rep.len();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> LengthContext {
        LengthContext::new(16.0, 16.0, 1000.0, 800.0)
    }

    #[test]
    fn light_dark_picks_a_side() {
        assert_eq!(substitute_light_dark("light-dark(white, black)", false).unwrap(), "white");
        assert_eq!(substitute_light_dark("1px solid light-dark(#eee, #333)", true).unwrap(), "1px solid #333");
        assert_eq!(substitute_light_dark("light-dark(rgb(1, 2, 3), light-dark(red, blue))", true).unwrap(), "blue");
        assert!(substitute_light_dark("light-dark(red)", true).is_none());
    }

    #[test]
    fn attr_substitutes_typed_values() {
        let get = |n: &str| match n {
            "data-w" => Some("120".to_string()),
            "data-c" => Some("tomato".to_string()),
            "title" => Some("Hi \"there\"".to_string()),
            _ => None,
        };
        assert_eq!(substitute_attr("attr(data-w px)", &get).unwrap(), "120px");
        assert_eq!(substitute_attr("calc(attr(data-w %) / 2)", &get).unwrap(), "calc(120% / 2)");
        assert_eq!(substitute_attr("attr(data-c type(<color>), red)", &get).unwrap(), "tomato");
        assert_eq!(substitute_attr("attr(data-missing px, 4px) attr(data-w px)", &get).unwrap(), "4px 120px");
        assert_eq!(substitute_attr("attr(title)", &get).unwrap(), "\"Hi \\\"there\\\"\"");
        assert_eq!(substitute_attr("attr(data-c px, 3px)", &get).unwrap(), "3px");
        assert!(substitute_attr("attr(data-missing px)", &get).is_none());
        // Not a call of attr(): part of another identifier.
        assert_eq!(substitute_attr("my-attr(x)", &get).unwrap(), "my-attr(x)");
    }

    #[test]
    fn registered_values_compute_and_interpolate() {
        let rule = |syntax: &str| PropertyRule { name: "--x".into(), syntax: syntax.into(), inherits: true, initial: None };
        let c = cx();
        assert_eq!(compute_registered(&rule("<length>"), "2em", &c, Color::BLACK).unwrap(), "32px");
        assert_eq!(compute_registered(&rule("<angle>"), "0.25turn", &c, Color::BLACK).unwrap(), "90deg");
        assert_eq!(compute_registered(&rule("<color>"), "red", &c, Color::BLACK).unwrap(), "rgba(255, 0, 0, 1)");
        assert_eq!(compute_registered(&rule("<number> | auto"), "auto", &c, Color::BLACK).unwrap(), "auto");
        assert!(compute_registered(&rule("<length>"), "red", &c, Color::BLACK).is_none());
        assert_eq!(compute_registered(&rule("*"), "anything at all", &c, Color::BLACK).unwrap(), "anything at all");
        let a = parse_typed("<angle>", "0deg", &c, Color::BLACK).unwrap();
        let b = parse_typed("<angle>", "360deg", &c, Color::BLACK).unwrap();
        assert_eq!(a.lerp(b, 0.25).unwrap().to_css(), "90deg");
        let a = parse_typed("<color>", "black", &c, Color::BLACK).unwrap();
        let b = parse_typed("<color>", "white", &c, Color::BLACK).unwrap();
        assert_eq!(a.lerp(b, 0.5).unwrap().to_css(), "rgba(128, 128, 128, 1)");
        let a = parse_typed("<length-percentage>", "0%", &c, Color::BLACK).unwrap();
        let b = parse_typed("<length-percentage>", "100%", &c, Color::BLACK).unwrap();
        assert_eq!(a.lerp(b, 0.5).unwrap().to_css(), "50%");
    }
}
