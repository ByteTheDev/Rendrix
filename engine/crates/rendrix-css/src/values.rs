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
    fn of(d: Dim) -> Option<Lin> {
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
        matches!(self, Dim::Calc(..) | Dim::Clamp(..))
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
    for c in s.chars() {
        if let Some(q) = quote {
            cur.push(c);
            if c == q {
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
/// keyword (the `fit-content(<length>)` function form is not supported).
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

/// `calc()` over absolute lengths, percentages and their mixture.
/// Pure-absolute and pure-percent expressions collapse to [`Dim::Px`]/[`Dim::Percent`];
/// mixed `100% - 20px` is kept as [`Dim::Calc`] (percent + absolute offset) and resolved
/// later against the containing-block basis via [`Dim::resolve`]. Viewport units are
/// baked to px here via [`LengthContext`].
fn calc(expr: &str, cx: &LengthContext) -> Option<Dim> {
    #[derive(Clone, Copy)]
    enum V {
        Abs(f32),
        Pct(f32),
        Num(f32),
        Mixed { pct: f32, abs: f32 },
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
    }
    fn tokenize(e: &str) -> Vec<String> {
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
    fn operand(t: &str, cx: &LengthContext) -> Option<V> {
        if let Some(d) = min_max_clamp(t, cx) {
            return match d {
                Dim::Px(v) => Some(V::Abs(v)),
                Dim::Percent(p) => Some(V::Pct(p)),
                _ => None,
            };
        }
        if let Some(inner) = strip_func(t, "calc").or_else(|| t.strip_prefix('(').and_then(|x| x.strip_suffix(')'))) {
            return match calc(inner, cx)? {
                Dim::Px(v) => Some(V::Abs(v)),
                Dim::Percent(p) => Some(V::Pct(p)),
                Dim::Calc(p, a) => Some(V::Mixed { pct: p, abs: a }),
                Dim::Auto | Dim::FitContent | Dim::Clamp(..) => None,
            };
        }
        let (n, unit) = split_number(t)?;
        Some(match unit.as_str() {
            "" => V::Num(n),
            "%" => V::Pct(n),
            u => V::Abs(abs_unit(n, u, cx)?),
        })
    }
    fn combine(a: V, b: V, op: &str) -> Option<V> {
        use V::*;
        // Addition/subtraction: lengths combine; pure + mixed yields mixed.
        if matches!(op, "+" | "-") {
            let s = if op == "+" { 1.0 } else { -1.0 };
            match (a, b) {
                (Abs(x), Abs(y)) => return Some(Abs(x + s * y)),
                (Pct(x), Pct(y)) => return Some(Pct(x + s * y)),
                (Num(x), Num(y)) => return Some(Num(x + s * y)),
                _ if a.is_length() && b.is_length() => {
                    let ap = a.pct_part().unwrap_or(0.0);
                    let bp = b.pct_part().unwrap_or(0.0);
                    let aa = a.abs_part().unwrap_or(0.0);
                    let ba = b.abs_part().unwrap_or(0.0);
                    let (pct, abs) = (ap + s * bp, aa + s * ba);
                    return Some(if pct == 0.0 {
                        Abs(abs)
                    } else if abs == 0.0 {
                        Pct(pct)
                    } else {
                        Mixed { pct, abs }
                    });
                }
                _ => return None,
            }
        }
        Some(match (a, b, op) {
            (Abs(x), Num(y), "*") | (Num(y), Abs(x), "*") => Abs(x * y),
            (Pct(x), Num(y), "*") | (Num(y), Pct(x), "*") => Pct(x * y),
            (Mixed { pct, abs }, Num(y), "*") | (Num(y), Mixed { pct, abs }, "*") => {
                let (p, v) = (pct * y, abs * y);
                if p == 0.0 {
                    Abs(v)
                } else if v == 0.0 {
                    Pct(p)
                } else {
                    Mixed { pct: p, abs: v }
                }
            }
            (Num(x), Num(y), "*") => Num(x * y),
            (Abs(x), Num(y), "/") if y != 0.0 => Abs(x / y),
            (Pct(x), Num(y), "/") if y != 0.0 => Pct(x / y),
            (Mixed { pct, abs }, Num(y), "/") if y != 0.0 => {
                let (p, v) = (pct / y, abs / y);
                if p == 0.0 {
                    Abs(v)
                } else if v == 0.0 {
                    Pct(p)
                } else {
                    Mixed { pct: p, abs: v }
                }
            }
            (Num(x), Num(y), "/") if y != 0.0 => Num(x / y),
            _ => return None,
        })
    }
    let toks = tokenize(expr);
    if toks.is_empty() {
        return None;
    }
    // First pass: * and /.
    let mut terms: Vec<V> = Vec::new();
    let mut ops: Vec<String> = Vec::new();
    let mut i = 0;
    let mut cur = operand(&toks[0], cx)?;
    i += 1;
    while i < toks.len() {
        let op = toks[i].as_str();
        let rhs = operand(toks.get(i + 1)?, cx)?;
        match op {
            "*" | "/" => cur = combine(cur, rhs, op)?,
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
        acc = combine(acc, terms[k + 1], op)?;
    }
    match acc {
        V::Abs(v) => Some(Dim::Px(v)),
        V::Pct(p) => Some(Dim::Percent(p)),
        V::Mixed { pct, abs } => Some(if pct == 0.0 {
            Dim::Px(abs)
        } else if abs == 0.0 {
            Dim::Percent(pct)
        } else {
            Dim::Calc(pct, abs)
        }),
        V::Num(v) if v == 0.0 => Some(Dim::Px(0.0)),
        V::Num(_) => None,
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
