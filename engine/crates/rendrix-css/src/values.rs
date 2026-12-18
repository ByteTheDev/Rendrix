//! Value-level parsing helpers: lengths, `calc()` on absolute operands, tokenising and `var()` substitution.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dim {
    Auto,
    Px(f32),
    Percent(f32),
    /// Mixed `calc()` result: `percent%` of the containing block plus an absolute `px` offset.
    /// `px` is already resolved (em/rem/vw/... baked via [`LengthContext`]).
    Calc(f32, f32),
    /// `fit-content`: shrink to fit — `max(min-content, min(available, max-content))`.
    /// Layout resolves it; [`Dim::resolve`] has no value for it.
    FitContent,
    /// `min()`/`max()`/`clamp()` mixing percentages with absolute lengths, as
    /// `clamp(lo, val, hi)` = `max(lo, min(val, hi))` over linear terms. `min(a, b)` is
    /// `clamp(-inf, a, b)` and `max(a, b)` is `clamp(a, b, +inf)`. Resolved against the
    /// containing block like [`Dim::Calc`].
    Clamp(Lin, Lin, Lin),
    /// Evaluate each endpoint against the same live basis before blending.
    Blend([Lin; 3], [Lin; 3], f32),
}

/// A linear length term: `pct`% of the basis plus `px` (which may be infinite for "no bound").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lin {
    pub pct: f32,
    pub px: f32,
}

impl Lin {
    pub const NEG_INF: Lin = Lin { pct: 0.0, px: f32::NEG_INFINITY };
    pub const INF: Lin = Lin { pct: 0.0, px: f32::INFINITY };
    pub fn resolve(self, basis: f32) -> f32 {
        if self.pct == 0.0 { self.px } else { basis * self.pct / 100.0 + self.px }
    }
    pub(crate) fn of(d: Dim) -> Option<Lin> {
        match d {
            Dim::Px(v) => Some(Lin { pct: 0.0, px: v }),
            Dim::Percent(p) => Some(Lin { pct: p, px: 0.0 }),
            Dim::Calc(p, v) => Some(Lin { pct: p, px: v }),
            _ => None,
        }
    }
}

impl Dim {
    pub fn px(self) -> Option<f32> {
        match self {
            Dim::Px(v) => Some(v),
            _ => None,
        }
    }
    pub fn resolve(self, basis: f32) -> Option<f32> {
        match self {
            Dim::Auto | Dim::FitContent => None,
            Dim::Px(v) => Some(v),
            Dim::Percent(p) => Some(basis * p / 100.0),
            Dim::Calc(p, px) => Some(basis * p / 100.0 + px),
            Dim::Blend(a, b, t) => {
                let eval = |[lo, v, hi]: [Lin; 3]| v.resolve(basis).min(hi.resolve(basis)).max(lo.resolve(basis));
                let start = eval(a);
                Some(start + (eval(b) - start) * t)
            }
            Dim::Clamp(lo, v, hi) => Some(v.resolve(basis).min(hi.resolve(basis)).max(lo.resolve(basis))),
        }
    }
    /// True when layout can resolve a size without measuring content.
    pub fn is_definite(self) -> bool {
        !matches!(self, Dim::Auto | Dim::FitContent)
    }
    /// The size keyword part of a `width`/`height`/`min-*`/`max-*` value, if one.
    pub fn keyword(self) -> Option<&'static str> {
        match self {
            Dim::Auto => Some("auto"),
            Dim::FitContent => Some("fit-content"),
            _ => None,
        }
    }
    /// True when this value came from a mixed `calc()` and needs a containing-block basis.
    pub fn is_calc(self) -> bool {
        matches!(self, Dim::Calc(..) | Dim::Clamp(..) | Dim::Blend(..))
    }
}

/// What lengths resolve against while computing a style.
#[derive(Debug, Clone, Copy)]
pub struct LengthContext {
    pub font_size: f32,
    pub root_font_size: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
    /// Content width of the nearest query container (`cqw`/`cqi`); the viewport width without one.
    pub container_w: f32,
    /// Content height of the nearest `container-type: size` ancestor (`cqh`/`cqb`); the viewport
    /// height without one.
    pub container_h: f32,
    /// The element's writing mode is vertical, so its inline axis is the physical height.
    pub vertical: bool,
}

impl LengthContext {
    pub fn new(font_size: f32, root_font_size: f32, vw: f32, vh: f32) -> Self {
        LengthContext { font_size, root_font_size, viewport_w: vw, viewport_h: vh, container_w: vw, container_h: vh, vertical: false }
    }
}

/// Split a value on top-level whitespace (respecting parentheses and quotes).
pub fn split_ws(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in s.chars() {
        if let Some(q) = quote {
            cur.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth -= 1;
                cur.push(c);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Split on top-level commas.
pub fn split_commas(s: &str) -> Vec<String> {
    crate::selector::split_top_level(s, ',').into_iter().map(|p| p.trim().to_string()).collect()
}

/// Parse a number with an optional unit. Returns (value, lowercase unit).
pub fn split_number(s: &str) -> Option<(f32, String)> {
    let s = s.trim();
    let end = s
        .char_indices()
        .find(|&(i, c)| {
            !(c.is_ascii_digit() || c == '.' || ((c == '-' || c == '+') && i == 0) || ((c == 'e' || c == 'E') && false))
        })
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    let num: f32 = s[..end].parse().ok()?;
    Some((num, s[end..].to_ascii_lowercase()))
}

pub fn parse_length(s: &str, cx: &LengthContext) -> Option<Dim> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("auto") {
        return Some(Dim::Auto);
    }
    if let Some(inner) = strip_func(s, "calc") {
        return calc(inner, cx);
    }
    if let Some(d) = min_max_clamp(s, cx) {
        return Some(d);
    }
    if is_math_function(s) {
        return calc(s, cx);
    }
    if let Some((n, unit)) = split_number(s) {
        return match unit.as_str() {
            "" if n == 0.0 => Some(Dim::Px(0.0)),
            "%" => Some(Dim::Percent(n)),
            u => abs_unit(n, u, cx).map(Dim::Px),
        };
    }
    None
}

/// Parse a `width`/`height`/`min-*`/`max-*` value: a length, `auto`, or the `fit-content`
/// keyword (`width` handles the `fit-content(<length>)` function form itself).
pub fn parse_size(s: &str, cx: &LengthContext) -> Option<Dim> {
    if s.trim().eq_ignore_ascii_case("fit-content") {
        return Some(Dim::FitContent);
    }
    parse_length(s, cx)
}

fn abs_unit(n: f32, unit: &str, cx: &LengthContext) -> Option<f32> {
    Some(match unit {
        "px" => n,
        "em" => n * cx.font_size,
        "rem" => n * cx.root_font_size,
        "ch" => n * cx.font_size * 0.5,
        "ex" => n * cx.font_size * 0.5,
        "vw" => n * cx.viewport_w / 100.0,
        "vh" => n * cx.viewport_h / 100.0,
        "vmin" => n * cx.viewport_w.min(cx.viewport_h) / 100.0,
        "vmax" => n * cx.viewport_w.max(cx.viewport_h) / 100.0,
        "cqw" => n * cx.container_w / 100.0,
        "cqh" => n * cx.container_h / 100.0,
        "cqi" => n * if cx.vertical { cx.container_h } else { cx.container_w } / 100.0,
        "cqb" => n * if cx.vertical { cx.container_w } else { cx.container_h } / 100.0,
        "cqmin" => n * cx.container_w.min(cx.container_h) / 100.0,
        "cqmax" => n * cx.container_w.max(cx.container_h) / 100.0,
        "pt" => n * 96.0 / 72.0,
        "pc" => n * 16.0,
        "in" => n * 96.0,
        "cm" => n * 96.0 / 2.54,
        "mm" => n * 96.0 / 25.4,
        "q" => n * 96.0 / 101.6,
        _ => return None,
    })
}

/// Parse a non-negative absolute length (no percent, no auto).
pub fn parse_px(s: &str, cx: &LengthContext) -> Option<f32> {
    match parse_length(s, cx)? {
        Dim::Px(v) => Some(v),
        _ => None,
    }
}

/// `min()`, `max()` and `clamp()` whose arguments reduce to one kind of length: all absolute
/// (px, em, rem, vw, vh… are baked to px by [`LengthContext`]) or all percentages. That covers
/// fluid type and spacing such as `clamp(1rem, 2.5vw, 2rem)`. Mixed absolute/percent arguments
/// (`min(100%, 640px)`) need layout-time resolution and are rejected, so the declaration is
/// dropped exactly like any other invalid value (and `rendrix check` reports it).
fn min_max_clamp(s: &str, cx: &LengthContext) -> Option<Dim> {
    let (kind, inner) = if let Some(i) = strip_func(s, "min") {
        ("min", i)
    } else if let Some(i) = strip_func(s, "max") {
        ("max", i)
    } else if let Some(i) = strip_func(s, "clamp") {
        ("clamp", i)
    } else {
        return None;
    };
    let args: Vec<Dim> = split_commas(inner).iter().map(|a| parse_length(a, cx)).collect::<Option<_>>()?;
    if args.is_empty() || (kind == "clamp" && args.len() != 3) {
        return None;
    }
    let (vals, pct) = if args.iter().all(|d| matches!(d, Dim::Px(_))) {
        (args.iter().map(|d| if let Dim::Px(v) = d { *v } else { 0.0 }).collect::<Vec<f32>>(), false)
    } else if args.iter().all(|d| matches!(d, Dim::Percent(_))) {
        (args.iter().map(|d| if let Dim::Percent(v) = d { *v } else { 0.0 }).collect::<Vec<f32>>(), true)
    } else {
        return mixed_min_max_clamp(kind, &args);
    };
    let v = match kind {
        "min" => vals.iter().copied().fold(f32::INFINITY, f32::min),
        "max" => vals.iter().copied().fold(f32::NEG_INFINITY, f32::max),
        // clamp(MIN, VAL, MAX) = max(MIN, min(VAL, MAX)); MIN wins over MAX per spec.
        _ => vals[1].min(vals[2]).max(vals[0]),
    };
    Some(if pct { Dim::Percent(v) } else { Dim::Px(v) })
}

/// Mixed-unit `min()`/`max()`/`clamp()` kept for layout as [`Dim::Clamp`]. Same-kind arguments
/// fold first (all px into one, all % into one), so `min(100%, 50%, 640px, 40em)` is
/// `min(50%, 640px)`. More than two distinct terms in `min()`/`max()` is not representable.
fn mixed_min_max_clamp(kind: &str, args: &[Dim]) -> Option<Dim> {
    let mut lins: Vec<Lin> = args.iter().map(|d| Lin::of(*d)).collect::<Option<_>>()?;
    if kind == "clamp" {
        return Some(Dim::Clamp(lins[0], lins[1], lins[2]));
    }
    let pick = |a: f32, b: f32| if kind == "min" { a.min(b) } else { a.max(b) };
    let fold = |lins: &mut Vec<Lin>, pure_px: bool| {
        let idx: Vec<usize> = (0..lins.len()).filter(|&i| if pure_px { lins[i].pct == 0.0 } else { lins[i].px == 0.0 && lins[i].pct != 0.0 }).collect();
        if idx.len() > 1 {
            let v = idx.iter().map(|&i| if pure_px { lins[i].px } else { lins[i].pct }).reduce(pick).unwrap();
            for &i in idx.iter().rev() {
                lins.remove(i);
            }
            lins.push(if pure_px { Lin { pct: 0.0, px: v } } else { Lin { pct: v, px: 0.0 } });
        }
    };
    fold(&mut lins, true);
    fold(&mut lins, false);
    match (kind, lins.as_slice()) {
        (_, [a]) => Some(if a.pct == 0.0 { Dim::Px(a.px) } else if a.px == 0.0 { Dim::Percent(a.pct) } else { Dim::Calc(a.pct, a.px) }),
        ("min", [a, b]) => Some(Dim::Clamp(Lin::NEG_INF, *a, *b)),
        ("max", [a, b]) => Some(Dim::Clamp(*a, *b, Lin::INF)),
        _ => None,
    }
}

pub fn strip_func<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let s = s.trim();
    let lower_ok = s.len() > name.len() + 2
        && s[..name.len()].eq_ignore_ascii_case(name)
        && s.as_bytes()[name.len()] == b'('
        && s.ends_with(')');
    if lower_ok {
        Some(&s[name.len() + 1..s.len() - 1])
    } else {
        None
    }
}

/// One operand or partial result of a `calc()`-family expression.
#[derive(Clone, Copy, Debug)]
enum V {
    Abs(f32),
    Pct(f32),
    Num(f32),
    /// An angle in radians (`45deg`, `atan2()` results).
    Ang(f32),
    Mixed { pct: f32, abs: f32 },
    /// A mixed-unit `min()`/`max()`/`clamp()` term, shifted or positively scaled by the
    /// surrounding expression (see [`Dim::Clamp`]).
    Clamp(Lin, Lin, Lin),
}

impl V {
    fn pct_part(self) -> Option<f32> {
        match self {
            V::Pct(p) => Some(p),
            V::Mixed { pct, .. } => Some(pct),
            _ => None,
        }
    }
    fn abs_part(self) -> Option<f32> {
        match self {
            V::Abs(a) => Some(a),
            V::Mixed { abs, .. } => Some(abs),
            _ => None,
        }
    }
    fn is_length(self) -> bool {
        matches!(self, V::Abs(_) | V::Pct(_) | V::Mixed { .. })
    }
    /// (kind, value) for single-kind values: 0 number, 1 absolute length, 2 percent, 3 angle.
    fn raw(self) -> Option<(u8, f32)> {
        match self {
            V::Num(v) => Some((0, v)),
            V::Abs(v) => Some((1, v)),
            V::Pct(v) => Some((2, v)),
            V::Ang(v) => Some((3, v)),
            V::Mixed { .. } | V::Clamp(..) => None,
        }
    }
    fn of(kind: u8, v: f32) -> V {
        match kind {
            0 => V::Num(v),
            1 => V::Abs(v),
            2 => V::Pct(v),
            _ => V::Ang(v),
        }
    }
    fn mixed(pct: f32, abs: f32) -> V {
        if pct == 0.0 {
            V::Abs(abs)
        } else if abs == 0.0 {
            V::Pct(pct)
        } else {
            V::Mixed { pct, abs }
        }
    }
}

/// Values of one kind, so `round(17px, 4px)` or `hypot(3px, 4px)` can work on raw numbers.
/// A bare `0` number is accepted alongside lengths, as CSS allows for unitless zero.
fn same_kind(vals: &[V]) -> Option<(u8, Vec<f32>)> {
    let raws: Vec<(u8, f32)> = vals.iter().map(|v| v.raw()).collect::<Option<_>>()?;
    let kind = raws.iter().map(|r| r.0).find(|k| *k != 0).unwrap_or(0);
    if raws.iter().any(|&(k, v)| k != kind && !(k == 0 && v == 0.0)) {
        return None;
    }
    Some((kind, raws.into_iter().map(|r| r.1).collect()))
}

fn calc_tokenize(e: &str) -> Vec<String> {
    let mut toks = Vec::new();
    let mut cur = String::new();
    let mut depth = 0;
    let chars: Vec<char> = e.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth -= 1;
                cur.push(c);
            }
            '+' | '-' | '*' | '/' if depth == 0 => {
                // '-'/'+' directly after an operator or at start is a sign; operators in calc need whitespace.
                let prev_ws = i > 0 && chars[i - 1].is_whitespace();
                let next_ws = i + 1 < chars.len() && chars[i + 1].is_whitespace();
                if (c == '*' || c == '/') || (prev_ws && next_ws) {
                    if !cur.trim().is_empty() {
                        toks.push(cur.trim().to_string());
                    }
                    cur.clear();
                    toks.push(c.to_string());
                } else {
                    cur.push(c);
                }
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.trim().is_empty() {
                    toks.push(cur.trim().to_string());
                }
                cur.clear();
            }
            c => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        toks.push(cur.trim().to_string());
    }
    toks
}

/// The CSS math functions evaluated inside (and in place of) `calc()`.
const MATH_FNS: &[&str] = &[
    "min", "max", "clamp", "round", "mod", "rem", "abs", "sign", "sin", "cos", "tan", "asin", "acos", "atan", "atan2",
    "pow", "sqrt", "hypot", "exp", "log",
];

/// True when `s` is a `calc()` or a CSS math function call such as `round(…)` or `sin(…)`.
pub fn is_math_function(s: &str) -> bool {
    let s = s.trim();
    let Some(open) = s.find('(') else { return false };
    let name = s[..open].to_ascii_lowercase();
    s.ends_with(')') && (name == "calc" || MATH_FNS.contains(&name.as_str()))
}

/// Evaluate a math function call (`round(up, 17px, 4px)`, `sin(30deg)`, `min(1, 2)`…).
/// Returns `None` when `t` is not one; `Some(None)` when it is but cannot be evaluated.
fn math_fn(t: &str, cx: &LengthContext) -> Option<Option<V>> {
    let open = t.find('(')?;
    if !t.ends_with(')') {
        return None;
    }
    let name = t[..open].to_ascii_lowercase();
    if !MATH_FNS.contains(&name.as_str()) {
        return None;
    }
    let mut parts = split_commas(&t[open + 1..t.len() - 1]);
    let mut strategy = "nearest".to_string();
    if name == "round" {
        if let Some(first) = parts.first() {
            let f = first.to_ascii_lowercase();
            if matches!(f.as_str(), "nearest" | "up" | "down" | "to-zero") {
                strategy = f;
                parts.remove(0);
            }
        }
    }
    let args: Option<Vec<V>> = parts.iter().map(|p| eval_expr(p, cx)).collect();
    let Some(args) = args else { return Some(None) };
    Some(apply_math(&name, &strategy, &args))
}

fn apply_math(name: &str, strategy: &str, args: &[V]) -> Option<V> {
    let num = |i: usize| match args.get(i) {
        Some(V::Num(v)) => Some(*v),
        _ => None,
    };
    // Trigonometry takes radians as a bare number, or an angle.
    let angle = |i: usize| match args.get(i) {
        Some(V::Num(v)) | Some(V::Ang(v)) => Some(*v),
        _ => None,
    };
    let finite = |v: V| match v.raw() {
        Some((_, x)) if x.is_nan() => None,
        _ => Some(v),
    };
    let v = match (name, args.len()) {
        ("min" | "max", n) if n >= 1 => {
            let (k, vals) = same_kind(args)?;
            let f = if name == "min" { f32::min } else { f32::max };
            V::of(k, vals.into_iter().reduce(f)?)
        }
        ("clamp", 3) => {
            let (k, v) = same_kind(args)?;
            V::of(k, v[1].min(v[2]).max(v[0]))
        }
        ("round", 1 | 2) => {
            let (k, a) = args[0].raw()?;
            let b = match args.get(1) {
                Some(b) => {
                    let (kb, b) = b.raw()?;
                    if kb != k {
                        return None;
                    }
                    b
                }
                None => 1.0,
            };
            if b == 0.0 {
                return None;
            }
            let q = a / b;
            let r = match strategy {
                "up" => q.ceil(),
                "down" => q.floor(),
                "to-zero" => q.trunc(),
                // Ties round towards +infinity, as in CSS.
                _ => (q + 0.5).floor(),
            };
            V::of(k, r * b)
        }
        ("mod" | "rem", 2) => {
            let (k, v) = same_kind(args)?;
            if v[1] == 0.0 {
                return None;
            }
            let q = v[0] / v[1];
            let q = if name == "mod" { q.floor() } else { q.trunc() };
            V::of(k, v[0] - v[1] * q)
        }
        ("abs", 1) => {
            let (k, a) = args[0].raw()?;
            V::of(k, a.abs())
        }
        ("sign", 1) => {
            let (_, a) = args[0].raw()?;
            V::Num(if a > 0.0 { 1.0 } else if a < 0.0 { -1.0 } else { 0.0 })
        }
        ("sin", 1) => V::Num(angle(0)?.sin()),
        ("cos", 1) => V::Num(angle(0)?.cos()),
        ("tan", 1) => V::Num(angle(0)?.tan()),
        ("asin", 1) => V::Ang(num(0)?.asin()),
        ("acos", 1) => V::Ang(num(0)?.acos()),
        ("atan", 1) => V::Ang(num(0)?.atan()),
        ("atan2", 2) => {
            let (_, v) = same_kind(args)?;
            V::Ang(v[0].atan2(v[1]))
        }
        ("pow", 2) => V::Num(num(0)?.powf(num(1)?)),
        ("sqrt", 1) => V::Num(num(0)?.sqrt()),
        ("exp", 1) => V::Num(num(0)?.exp()),
        ("log", 1) => V::Num(num(0)?.ln()),
        ("log", 2) => V::Num(num(0)?.ln() / num(1)?.ln()),
        ("hypot", n) if n >= 1 => {
            let (k, v) = same_kind(args)?;
            V::of(k, v.iter().map(|x| x * x).sum::<f32>().sqrt())
        }
        _ => return None,
    };
    finite(v)
}

fn calc_operand(t: &str, cx: &LengthContext) -> Option<V> {
    if let Some(inner) = strip_func(t, "calc").or_else(|| t.strip_prefix('(').and_then(|x| x.strip_suffix(')'))) {
        return eval_expr(inner, cx);
    }
    if let Some(r) = math_fn(t, cx) {
        if r.is_some() {
            return r;
        }
        // Mixed-unit min()/max()/clamp() stays a clamp for layout to resolve.
        return match min_max_clamp(t, cx)? {
            Dim::Clamp(lo, v, hi) => Some(V::Clamp(lo, v, hi)),
            Dim::Calc(p, a) => Some(V::mixed(p, a)),
            _ => None,
        };
    }
    match t.to_ascii_lowercase().as_str() {
        "pi" => return Some(V::Num(std::f32::consts::PI)),
        "-pi" => return Some(V::Num(-std::f32::consts::PI)),
        "e" => return Some(V::Num(std::f32::consts::E)),
        "-e" => return Some(V::Num(-std::f32::consts::E)),
        "infinity" => return Some(V::Num(f32::INFINITY)),
        "-infinity" => return Some(V::Num(f32::NEG_INFINITY)),
        _ => {}
    }
    let (n, unit) = split_number(t)?;
    Some(match unit.as_str() {
        "" => V::Num(n),
        "%" => V::Pct(n),
        "deg" => V::Ang(n.to_radians()),
        "rad" => V::Ang(n),
        "grad" => V::Ang(n * std::f32::consts::PI / 200.0),
        "turn" => V::Ang(n * std::f32::consts::TAU),
        u => V::Abs(abs_unit(n, u, cx)?),
    })
}

fn calc_combine(a: V, b: V, op: &str) -> Option<V> {
    use V::*;
    // Addition/subtraction: lengths combine; pure + mixed yields mixed.
    if matches!(op, "+" | "-") {
        let s = if op == "+" { 1.0 } else { -1.0 };
        return match (a, b) {
            (Abs(x), Abs(y)) => Some(Abs(x + s * y)),
            (Pct(x), Pct(y)) => Some(Pct(x + s * y)),
            (Num(x), Num(y)) => Some(Num(x + s * y)),
            (Ang(x), Ang(y)) => Some(Ang(x + s * y)),
            // clamp(lo, v, hi) + c = clamp(lo + c, v + c, hi + c). `c - clamp()` would flip
            // min and max, which a single clamp cannot express.
            (Clamp(lo, v, hi), c) if c.is_length() => {
                let (cp, ca) = (s * c.pct_part().unwrap_or(0.0), s * c.abs_part().unwrap_or(0.0));
                let sh = |l: Lin| Lin { pct: l.pct + cp, px: l.px + ca };
                Some(Clamp(sh(lo), sh(v), sh(hi)))
            }
            (c, Clamp(lo, v, hi)) if c.is_length() && s > 0.0 => calc_combine(Clamp(lo, v, hi), c, "+"),
            _ if a.is_length() && b.is_length() => {
                let ap = a.pct_part().unwrap_or(0.0);
                let bp = b.pct_part().unwrap_or(0.0);
                let aa = a.abs_part().unwrap_or(0.0);
                let ba = b.abs_part().unwrap_or(0.0);
                Some(V::mixed(ap + s * bp, aa + s * ba))
            }
            _ => None,
        };
    }
    let scale = |v: V, k: f32| -> V {
        match v {
            Abs(x) => Abs(x * k),
            Pct(x) => Pct(x * k),
            Num(x) => Num(x * k),
            Ang(x) => Ang(x * k),
            Mixed { pct, abs } => V::mixed(pct * k, abs * k),
            Clamp(lo, v, hi) => {
                let sc = |l: Lin| Lin { pct: l.pct * k, px: l.px * k };
                Clamp(sc(lo), sc(v), sc(hi))
            }
        }
    };
    match (a, b, op) {
        // Scaling a clamp by a negative number would swap its bounds' roles.
        (Clamp(..), Num(y), _) | (Num(y), Clamp(..), "*") if y <= 0.0 => None,
        (v, Num(y), "*") | (Num(y), v, "*") => Some(scale(v, y)),
        (v, Num(y), "/") if y != 0.0 => Some(scale(v, 1.0 / y)),
        // Same-type division gives a number: `calc(100vw / 1px)`.
        (Abs(x), Abs(y), "/") | (Pct(x), Pct(y), "/") | (Ang(x), Ang(y), "/") if y != 0.0 => Some(Num(x / y)),
        _ => None,
    }
}

/// Evaluate a `calc()` body with `*`/`/` binding tighter than `+`/`-`.
fn eval_expr(expr: &str, cx: &LengthContext) -> Option<V> {
    let toks = calc_tokenize(expr);
    if toks.is_empty() {
        return None;
    }
    let mut terms: Vec<V> = Vec::new();
    let mut ops: Vec<String> = Vec::new();
    let mut cur = calc_operand(&toks[0], cx)?;
    let mut i = 1;
    while i < toks.len() {
        let op = toks[i].as_str();
        let rhs = calc_operand(toks.get(i + 1)?, cx)?;
        match op {
            "*" | "/" => cur = calc_combine(cur, rhs, op)?,
            "+" | "-" => {
                terms.push(cur);
                ops.push(op.to_string());
                cur = rhs;
            }
            _ => return None,
        }
        i += 2;
    }
    terms.push(cur);
    let mut acc = terms[0];
    for (k, op) in ops.iter().enumerate() {
        acc = calc_combine(acc, terms[k + 1], op)?;
    }
    match acc.raw() {
        Some((_, v)) if v.is_nan() => None,
        _ => Some(acc),
    }
}

/// `calc()` over absolute lengths, percentages and their mixture, including the CSS math
/// functions (`round()`, `mod()`, `abs()`, `sin()`, `pow()`, `hypot()`…).
/// Pure-absolute and pure-percent expressions collapse to [`Dim::Px`]/[`Dim::Percent`];
/// mixed `100% - 20px` is kept as [`Dim::Calc`] (percent + absolute offset) and resolved
/// later against the containing-block basis via [`Dim::resolve`]. Viewport units are
/// baked to px here via [`LengthContext`].
fn calc(expr: &str, cx: &LengthContext) -> Option<Dim> {
    match eval_expr(expr, cx)? {
        V::Abs(v) if v.is_finite() => Some(Dim::Px(v)),
        V::Pct(p) if p.is_finite() => Some(Dim::Percent(p)),
        V::Mixed { pct, abs } if pct.is_finite() && abs.is_finite() => Some(Dim::Calc(pct, abs)),
        V::Clamp(lo, v, hi) => Some(Dim::Clamp(lo, v, hi)),
        V::Num(v) if v == 0.0 => Some(Dim::Px(0.0)),
        _ => None,
    }
}

/// A unitless number given as `calc()` or a math function (`calc(1 / 3)`, `round(2.6)`,
/// `sin(30deg)`), for properties such as `opacity`, `line-height` and `flex-grow`.
/// A math function inside a colour component (`oklch(70% 0.15 calc(var(--h) + 30))`),
/// rewritten as the plain number, percentage or angle the colour parser reads.
pub fn math_component(s: &str) -> Option<String> {
    if !is_math_function(s) {
        return None;
    }
    let cx = LengthContext::new(16.0, 16.0, 0.0, 0.0);
    match eval_expr(s.trim(), &cx)? {
        V::Num(v) if v.is_finite() => Some(format!("{v}")),
        V::Pct(p) if p.is_finite() => Some(format!("{p}%")),
        V::Ang(r) if r.is_finite() => Some(format!("{}deg", r.to_degrees())),
        _ => None,
    }
}

pub fn math_number(s: &str, cx: &LengthContext) -> Option<f32> {
    if !is_math_function(s) {
        return None;
    }
    match eval_expr(s.trim(), cx)? {
        V::Num(v) if v.is_finite() => Some(v),
        _ => None,
    }
}

/// An angle in radians given as `calc()` or a math function (`calc(45deg * 2)`, `atan2(1, 1)`).
pub fn math_angle(s: &str, cx: &LengthContext) -> Option<f32> {
    if !is_math_function(s) {
        return None;
    }
    match eval_expr(s.trim(), cx)? {
        V::Ang(v) if v.is_finite() => Some(v),
        V::Num(v) if v == 0.0 => Some(0.0),
        _ => None,
    }
}

/// True when a declaration value can resolve against the viewport size.
///
/// Conservative by design: any `var()` reference may substitute a viewport-relative
/// length, so values containing `var(` are treated as viewport-dependent. Otherwise a
/// viewport unit only counts when it directly follows a number (`10vw`, `.5vh`),
/// so identifiers that merely contain those letters (font names, URLs) do not trip it.
pub fn value_uses_viewport_units(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    if lower.contains("var(") || lower.contains("env(") {
        return true;
    }
    // Container units fall back to the viewport when there is no container, so they count too.
    has_unit(&lower, &["vw", "vh", "vmin", "vmax"]) || value_uses_container_units(&lower)
}

/// True when a declaration value contains a container query length unit.
pub fn value_uses_container_units(v: &str) -> bool {
    has_unit(&v.to_ascii_lowercase(), &["cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax"])
}

fn has_unit(lower: &str, units: &[&str]) -> bool {
    let b = lower.as_bytes();
    for needle in units.iter().map(|u| u.as_bytes()) {
        let mut i = 0;
        while i + needle.len() <= b.len() {
            if &b[i..i + needle.len()] == needle {
                let prev = if i == 0 { b' ' } else { b[i - 1] };
                if prev.is_ascii_digit() || prev == b'.' {
                    return true;
                }
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }
    false
}

/// Parse a time value (`200ms`, `0.3s`) to seconds.
pub fn parse_time(s: &str) -> Option<f32> {
    let (n, u) = split_number(s)?;
    match u.as_str() {
        "s" => Some(n),
        "ms" => Some(n / 1000.0),
        _ => None,
    }
}

/// Resolve `env(name, fallback)` references (safe-area insets, keyboard height). Unknown names use
/// the fallback; with no fallback the declaration is invalid (`None`), as in CSS.
pub fn substitute_env(value: &str, safe_area: [f32; 4], keyboard_h: f32) -> Option<String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(pos) = rest.find("env(") {
        // `env(` must not be the tail of another identifier (e.g. `xenv(`).
        if rest[..pos].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_') {
            out.push_str(&rest[..pos + 4]);
            rest = &rest[pos + 4..];
            continue;
        }
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        let mut level = 1;
        let mut end = None;
        for (i, c) in after.char_indices() {
            match c {
                '(' => level += 1,
                ')' => {
                    level -= 1;
                    if level == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end?;
        let inner = &after[..end];
        let (name, fallback) = match inner.find(',') {
            Some(c) => (inner[..c].trim(), Some(inner[c + 1..].trim())),
            None => (inner.trim(), None),
        };
        let px = match name.to_ascii_lowercase().as_str() {
            "safe-area-inset-top" => Some(safe_area[0]),
            "safe-area-inset-right" => Some(safe_area[1]),
            "safe-area-inset-bottom" => Some(safe_area[2]),
            "safe-area-inset-left" => Some(safe_area[3]),
            "keyboard-inset-height" => Some(keyboard_h),
            _ => None,
        };
        match px {
            Some(v) => out.push_str(&format!("{v}px")),
            None => out.push_str(fallback?),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Resolve all `var(--x, fallback)` references. Returns `None` if a variable is undefined with no fallback.
pub fn substitute_vars(value: &str, vars: &BTreeMap<String, String>) -> Option<String> {
    substitute_depth(value, vars, 0)
}

fn substitute_depth(value: &str, vars: &BTreeMap<String, String>, depth: u32) -> Option<String> {
    if depth > 16 {
        return None;
    }
    let mut out = String::new();
    let mut rest = value;
    while let Some(pos) = rest.find("var(") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 4..];
        let mut level = 1;
        let mut end = None;
        for (i, c) in after.char_indices() {
            match c {
                '(' => level += 1,
                ')' => {
                    level -= 1;
                    if level == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let end = end?;
        let inner = &after[..end];
        let (name, fallback) = match inner.find(',') {
            Some(c) => (inner[..c].trim(), Some(inner[c + 1..].trim())),
            None => (inner.trim(), None),
        };
        let resolved = match vars.get(name) {
            Some(v) => substitute_depth(v, vars, depth + 1)?,
            None => substitute_depth(fallback?, vars, depth + 1)?,
        };
        out.push_str(&resolved);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> LengthContext {
        LengthContext::new(20.0, 16.0, 1000.0, 500.0)
    }

    #[test]
    fn env_substitution() {
        let sa = [44.0, 0.0, 34.0, 8.0];
        assert_eq!(substitute_env("env(safe-area-inset-top)", sa, 0.0).unwrap(), "44px");
        assert_eq!(substitute_env("calc(10px + env(safe-area-inset-bottom, 0px))", sa, 0.0).unwrap(), "calc(10px + 34px)");
        assert_eq!(substitute_env("env(nope, 7px) env(keyboard-inset-height)", sa, 300.0).unwrap(), "7px 300px");
        assert!(substitute_env("env(nope)", sa, 0.0).is_none());
        assert_eq!(substitute_env("10px", sa, 0.0).unwrap(), "10px");
    }

    #[test]
    fn min_max_clamp() {
        // cx: em = 20px, rem = 16px, viewport 1000 x 500.
        assert_eq!(parse_length("clamp(1rem, 2.5vw, 2rem)", &cx()), Some(Dim::Px(25.0)));
        assert_eq!(parse_length("clamp(1rem, 1vw, 2rem)", &cx()), Some(Dim::Px(16.0)), "below the floor");
        assert_eq!(parse_length("clamp(1rem, 10vw, 2rem)", &cx()), Some(Dim::Px(32.0)), "above the ceiling");
        assert_eq!(parse_length("min(40px, 3em)", &cx()), Some(Dim::Px(40.0)));
        assert_eq!(parse_length("max(40px, 3em, 1vw)", &cx()), Some(Dim::Px(60.0)));
        assert_eq!(parse_length("min(50%, 80%)", &cx()), Some(Dim::Percent(50.0)));
        assert_eq!(parse_length("calc(clamp(10px, 5vw, 20px) + 4px)", &cx()), Some(Dim::Px(24.0)));
        assert_eq!(parse_length("max(calc(10px * 2), 1em)", &cx()), Some(Dim::Px(20.0)));
        let ninf = Lin::NEG_INF;
        let (pct, px) = (|p| Lin { pct: p, px: 0.0 }, |v| Lin { pct: 0.0, px: v });
        assert_eq!(parse_length("min(100%, 640px)", &cx()), Some(Dim::Clamp(ninf, pct(100.0), px(640.0))), "mixed units resolve at layout time");
        assert_eq!(parse_length("min(100%, 50%, 640px, 2em)", &cx()), Some(Dim::Clamp(ninf, px(40.0), pct(50.0))), "same-kind terms fold");
        assert_eq!(parse_length("max(50%, 200px)", &cx()), Some(Dim::Clamp(pct(50.0), px(200.0), Lin::INF)));
        assert_eq!(parse_length("clamp(200px, 50%, calc(100% - 20px))", &cx()), Some(Dim::Clamp(px(200.0), pct(50.0), Lin { pct: 100.0, px: -20.0 })));
        let d = parse_length("min(100%, 640px)", &cx()).unwrap();
        assert_eq!((d.resolve(400.0), d.resolve(1000.0)), (Some(400.0), Some(640.0)));
        let c = parse_length("clamp(200px, 50%, 300px)", &cx()).unwrap();
        assert_eq!((c.resolve(100.0), c.resolve(500.0), c.resolve(2000.0)), (Some(200.0), Some(250.0), Some(300.0)));
        assert_eq!(parse_length("min(10%, 20%, 1px, 2px, calc(50% + 1px))", &cx()), None, "three distinct terms");
        assert_eq!(parse_length("clamp(1px, 2px)", &cx()), None, "clamp takes three arguments");
    }

    #[test]
    fn units() {
        assert_eq!(parse_length("2em", &cx()), Some(Dim::Px(40.0)));
        assert_eq!(parse_length("2rem", &cx()), Some(Dim::Px(32.0)));
        assert_eq!(parse_length("10vw", &cx()), Some(Dim::Px(100.0)));
        assert_eq!(parse_length("50%", &cx()), Some(Dim::Percent(50.0)));
        assert_eq!(parse_length("0", &cx()), Some(Dim::Px(0.0)));
        assert_eq!(parse_length("-4px", &cx()), Some(Dim::Px(-4.0)));
        assert_eq!(parse_length("auto", &cx()), Some(Dim::Auto));
        assert_eq!(parse_length("12", &cx()), None, "unitless non-zero is invalid");
        assert_eq!(parse_length("1in", &cx()), Some(Dim::Px(96.0)));
    }

    #[test]
    fn container_units() {
        let mut c = cx();
        c.container_w = 400.0;
        c.container_h = 200.0;
        assert_eq!(parse_length("10cqw", &c), Some(Dim::Px(40.0)));
        assert_eq!(parse_length("10cqi", &c), Some(Dim::Px(40.0)));
        assert_eq!(parse_length("10cqh", &c), Some(Dim::Px(20.0)));
        assert_eq!(parse_length("10cqb", &c), Some(Dim::Px(20.0)));
        assert_eq!(parse_length("10cqmin", &c), Some(Dim::Px(20.0)));
        assert_eq!(parse_length("10cqmax", &c), Some(Dim::Px(40.0)));
        assert_eq!(parse_length("calc(100% - 5cqw)", &c), Some(Dim::Calc(100.0, -20.0)));
        assert_eq!(parse_length("10cqw", &cx()), Some(Dim::Px(100.0)), "viewport without a container");
        assert!(value_uses_container_units("calc(1px + 2CQMIN)"));
        assert!(value_uses_viewport_units("5cqw"));
        assert!(!value_uses_container_units("10vw acquire.png"));
    }

    #[test]
    fn calc_same_kind() {
        assert_eq!(parse_length("calc(10px + 2em)", &cx()), Some(Dim::Px(50.0)));
        assert_eq!(parse_length("calc(100% / 4)", &cx()), Some(Dim::Percent(25.0)));
        assert_eq!(parse_length("calc(2 * (3px + 1px))", &cx()), Some(Dim::Px(8.0)));
    }

    #[test]
    fn css_math_functions() {
        let c = cx();
        let px = |s: &str| parse_length(s, &c);
        // Stepped values.
        assert_eq!(px("round(17px, 4px)"), Some(Dim::Px(16.0)));
        assert_eq!(px("round(up, 17px, 4px)"), Some(Dim::Px(20.0)));
        assert_eq!(px("round(down, 19px, 4px)"), Some(Dim::Px(16.0)));
        assert_eq!(px("round(to-zero, -19px, 4px)"), Some(Dim::Px(-16.0)));
        assert_eq!(px("calc(round(2.5) * 10px)"), Some(Dim::Px(30.0)));
        assert_eq!(px("mod(-7px, 3px)"), Some(Dim::Px(2.0)));
        assert_eq!(px("rem(-7px, 3px)"), Some(Dim::Px(-1.0)));
        assert_eq!(px("abs(-12px)"), Some(Dim::Px(12.0)));
        assert_eq!(px("calc(sign(-4px) * 8px)"), Some(Dim::Px(-8.0)));
        assert_eq!(px("hypot(3px, 4px)"), Some(Dim::Px(5.0)));
        assert_eq!(px("calc(pow(2, 3) * 1px)"), Some(Dim::Px(8.0)));
        assert_eq!(px("calc(sqrt(16) * 1em)"), Some(Dim::Px(80.0)));
        assert_eq!(px("round(10%, 3%)"), Some(Dim::Percent(9.0)));
        // Trig over angles or radians, in lengths.
        let near = |s: &str, want: f32| {
            let got = px(s).and_then(|d| d.px()).unwrap_or(f32::NAN);
            assert!((got - want).abs() < 1e-3, "{s}: {got} != {want}");
        };
        near("calc(100px * sin(30deg))", 50.0);
        near("calc(100px * cos(0.25turn))", 0.0);
        near("calc(10px * tan(45deg))", 10.0);
        near("calc(100px * sin(pi / 6))", 50.0);
        near("calc(exp(1) * 1px)", std::f32::consts::E);
        near("calc(log(8, 2) * 1px)", 3.0);
        // Numbers and angles in their own positions.
        assert_eq!(math_number("calc(1 / 4)", &c), Some(0.25));
        assert_eq!(math_number("round(2.4)", &c), Some(2.0));
        assert_eq!(math_number("min(1, 0.5, 2)", &c), Some(0.5));
        assert_eq!(math_number("clamp(0, 1.5, 1)", &c), Some(1.0));
        assert_eq!(math_number("calc(160px / 1px)", &c), Some(160.0));
        let a = math_angle("atan2(1, 1)", &c).unwrap();
        assert!((a - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
        assert!((math_angle("calc(45deg * 2)", &c).unwrap() - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        // Invalid: mismatched kinds, division by zero, a length where a number belongs.
        assert_eq!(px("round(17px, 4)"), None);
        assert_eq!(px("mod(5px, 0px)"), None);
        assert_eq!(px("calc(sqrt(4px))"), None);
        assert_eq!(px("calc(sqrt(-1) * 1px)"), None);
        assert_eq!(math_number("calc(1px)", &c), None);
        // Mixed min()/max()/clamp() nested in calc() shift and scale as a whole.
        let d = px("calc(min(100%, 600px) - 2rem)").unwrap();
        assert_eq!(d.resolve(400.0), Some(400.0 - 32.0));
        assert_eq!(d.resolve(1000.0), Some(600.0 - 32.0));
        let d = px("calc(clamp(200px, 50%, 400px) / 2 + 10px)").unwrap();
        assert_eq!(d.resolve(300.0), Some(110.0));
        assert_eq!(d.resolve(600.0), Some(160.0));
        assert_eq!(d.resolve(1000.0), Some(210.0));
        assert_eq!(px("calc(10px - min(100%, 600px))"), None);
        assert_eq!(px("calc(min(100%, 600px) * -1)"), None);
    }

    #[test]
    fn calc_mixed_units() {
        // Mixed percent + absolute is preserved as Calc and resolved against a basis.
        assert_eq!(parse_length("calc(100% - 20px)", &cx()), Some(Dim::Calc(100.0, -20.0)));
        assert_eq!(parse_length("calc(100% - 20px)", &cx()).unwrap().resolve(400.0), Some(380.0));
        assert_eq!(parse_length("calc(50% + 10px)", &cx()).unwrap().resolve(200.0), Some(110.0));
        // Pure kinds still collapse; viewport units bake to px before mixing.
        assert_eq!(parse_length("calc(50% + 50%)", &cx()), Some(Dim::Percent(100.0)));
        assert_eq!(parse_length("calc(10px + 2em)", &cx()), Some(Dim::Px(50.0)));
        assert_eq!(parse_length("calc((100% - 20px) / 2)", &cx()).unwrap().resolve(400.0), Some(190.0));
        assert_eq!(parse_length("calc(2 * (100% - 20px))", &cx()).unwrap().resolve(400.0), Some(760.0));
        assert_eq!(parse_length("calc(10vw + 10%)", &cx()), Some(Dim::Calc(10.0, 100.0)));
        assert_eq!(parse_length("calc(100% - 20px)", &cx()).unwrap().resolve(1000.0), Some(980.0));
        // Invalid: length * length, or bare numbers.
        assert_eq!(parse_length("calc(10px * 20px)", &cx()), None);
        assert_eq!(parse_length("calc(10 + 20)", &cx()), None);
    }

    #[test]
    fn vars() {
        let mut v = BTreeMap::new();
        v.insert("--a".to_string(), "10px".to_string());
        v.insert("--b".to_string(), "var(--a)".to_string());
        assert_eq!(substitute_vars("var(--b) var(--c, 3px)", &v).unwrap(), "10px 3px");
        assert!(substitute_vars("var(--missing)", &v).is_none());
        v.insert("--loop".to_string(), "var(--loop)".to_string());
        assert!(substitute_vars("var(--loop)", &v).is_none());
    }

    #[test]
    fn viewport_unit_detection() {
        // P3: only real viewport units count, and var() is conservatively dependent.
        assert!(value_uses_viewport_units("10vw"));
        assert!(value_uses_viewport_units("calc(100% - 2vmin)"));
        assert!(value_uses_viewport_units(".5vh"));
        assert!(value_uses_viewport_units("var(--w)"));
        assert!(value_uses_viewport_units("var(--w, 10vw)"));
        assert!(!value_uses_viewport_units("10px"));
        assert!(!value_uses_viewport_units("50%"));
        assert!(!value_uses_viewport_units("2em"));
        assert!(!value_uses_viewport_units("review"));
        assert!(!value_uses_viewport_units("\"navhigh\""));
        assert!(!value_uses_viewport_units("url(image-vw.png)"));
    }

    #[test]
    fn whitespace_splitting() {
        assert_eq!(split_ws("1px solid rgb(1, 2, 3)"), vec!["1px", "solid", "rgb(1, 2, 3)"]);
    }
}
