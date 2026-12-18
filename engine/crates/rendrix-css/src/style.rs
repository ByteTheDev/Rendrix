//! The computed style struct: the single contract between the CSS engine, layout and paint.

use crate::color::Color;
use crate::values::Dim;
use std::collections::BTreeMap;
use std::sync::Arc;

macro_rules! keyword_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident => $kw:literal),+ $(,)? } default $def:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant),+ }
        impl Default for $name { fn default() -> Self { $name::$def } }
        impl $name {
            pub fn parse(s: &str) -> Option<Self> {
                match s.trim().to_ascii_lowercase().as_str() { $($kw => Some($name::$variant),)+ _ => None }
            }
        }
    };
}

keyword_enum!(
    /// `scroll-behavior`: `smooth` eases programmatic scrolls of this box.
    ScrollBehavior { Auto => "auto", Smooth => "smooth" } default Auto);
keyword_enum!(
    /// `appearance`: `none` drops native control drawing (check marks, slider tracks).
    Appearance { Auto => "auto", None => "none", MenulistButton => "menulist-button", Textfield => "textfield", Button => "button", Checkbox => "checkbox", Radio => "radio" } default Auto);
keyword_enum!(
    /// `list-style-position`: `outside` hangs the marker left of the item; `inside` flows it with the text.
    ListStylePosition { Outside => "outside", Inside => "inside" } default Outside);
keyword_enum!(
    /// `scrollbar-width`: the overlay scrollbar's thickness, or `none` to hide it.
    ScrollbarWidth { Auto => "auto", Thin => "thin", None => "none" } default Auto);
keyword_enum!(
    /// `background-attachment`: `fixed` positions the background against the viewport.
    BackgroundAttachment { Scroll => "scroll", Fixed => "fixed", Local => "local" } default Scroll);

/// Placeholder delimiters for `counter()` / `counters()` inside a computed `content` string;
/// the box tree replaces them with the counter values in document order.
pub const COUNTER_OPEN: char = '\u{E000}';
pub const COUNTER_SEP: char = '\u{E002}';
pub const COUNTER_CLOSE: char = '\u{E001}';

/// `list-style-type`: the marker an `li` draws.
#[derive(Debug, Clone, PartialEq, Eq, Default, Hash)]
pub enum ListStyleType {
    None,
    #[default]
    Disc,
    Circle,
    Square,
    Decimal,
    DecimalLeadingZero,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    LowerGreek,
    /// A literal string marker (`list-style-type: "→ "`).
    String(String),
}

impl ListStyleType {
    pub fn parse(v: &str) -> Option<ListStyleType> {
        let t = v.trim();
        if (t.starts_with('"') && t.ends_with('"') || t.starts_with('\'') && t.ends_with('\'')) && t.len() >= 2 {
            return Some(ListStyleType::String(t[1..t.len() - 1].to_string()));
        }
        Some(match t.to_ascii_lowercase().as_str() {
            "none" => ListStyleType::None,
            "disc" | "disclosure-closed" | "disclosure-open" => ListStyleType::Disc,
            "circle" => ListStyleType::Circle,
            "square" => ListStyleType::Square,
            "decimal" => ListStyleType::Decimal,
            "decimal-leading-zero" => ListStyleType::DecimalLeadingZero,
            "lower-alpha" | "lower-latin" => ListStyleType::LowerAlpha,
            "upper-alpha" | "upper-latin" => ListStyleType::UpperAlpha,
            "lower-roman" => ListStyleType::LowerRoman,
            "upper-roman" => ListStyleType::UpperRoman,
            "lower-greek" => ListStyleType::LowerGreek,
            _ => return None,
        })
    }

    /// The counter representation of `n` in this style, without a suffix (`counter()` text).
    pub fn format(&self, n: i32) -> String {
        fn alpha(mut n: i32, base: &[char]) -> String {
            if n <= 0 {
                return n.to_string();
            }
            let mut out = Vec::new();
            while n > 0 {
                n -= 1;
                out.push(base[(n % base.len() as i32) as usize]);
                n /= base.len() as i32;
            }
            out.iter().rev().collect()
        }
        fn roman(n: i32) -> String {
            if !(1..4000).contains(&n) {
                return n.to_string();
            }
            let table = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
            let (mut n, mut s) = (n, String::new());
            for (v, r) in table {
                while n >= v {
                    s.push_str(r);
                    n -= v;
                }
            }
            s
        }
        let latin: Vec<char> = ('a'..='z').collect();
        let greek: Vec<char> = "αβγδεζηθικλμνξοπρστυφχψω".chars().collect();
        match self {
            ListStyleType::None => String::new(),
            ListStyleType::Disc => "\u{2022}".into(),
            ListStyleType::Circle => "\u{25E6}".into(),
            ListStyleType::Square => "\u{25AA}".into(),
            ListStyleType::Decimal => n.to_string(),
            ListStyleType::DecimalLeadingZero => format!("{n:02}"),
            ListStyleType::LowerAlpha => alpha(n, &latin),
            ListStyleType::UpperAlpha => alpha(n, &latin).to_uppercase(),
            ListStyleType::LowerRoman => roman(n),
            ListStyleType::UpperRoman => roman(n).to_uppercase(),
            ListStyleType::LowerGreek => alpha(n, &greek),
            ListStyleType::String(s) => s.clone(),
        }
    }

    /// The marker text for the item at 1-based ordinal `n`, including its trailing separator.
    pub fn marker(&self, n: i32) -> Option<String> {
        Some(match self {
            ListStyleType::None => return None,
            ListStyleType::String(s) => s.clone(),
            ListStyleType::Disc | ListStyleType::Circle | ListStyleType::Square => format!("{} ", self.format(n)),
            _ => format!("{}. ", self.format(n)),
        })
    }
}

keyword_enum!(
    /// `border-collapse`: `collapse` merges the borders of adjacent table cells.
    BorderCollapse { Separate => "separate", Collapse => "collapse" } default Separate);
/// `color-scheme`: `normal` and `light` render light; `dark` renders dark; `light dark`
/// follows the user's preference (`prefers-color-scheme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorScheme {
    #[default]
    Normal,
    Light,
    Dark,
    LightDark,
}

/// The default accent (`accent-color: auto`) for checked controls and range sliders.
pub const DEFAULT_ACCENT: Color = Color::rgba(0.102, 0.451, 0.91, 1.0);

impl ColorScheme {
    pub fn parse(v: &str) -> Option<ColorScheme> {
        let (mut light, mut dark) = (false, false);
        for w in v.split_whitespace() {
            match w.to_ascii_lowercase().as_str() {
                "normal" => return (v.split_whitespace().count() == 1).then_some(ColorScheme::Normal),
                "light" => light = true,
                "dark" => dark = true,
                "only" => {}
                // Unknown custom scheme names are allowed and ignored.
                _ => {}
            }
        }
        Some(match (light, dark) {
            (true, true) => ColorScheme::LightDark,
            (false, true) => ColorScheme::Dark,
            _ => ColorScheme::Light,
        })
    }
    /// The used scheme is dark, given whether the user prefers dark.
    pub fn is_dark(self, prefers_dark: bool) -> bool {
        match self {
            ColorScheme::Normal | ColorScheme::Light => false,
            ColorScheme::Dark => true,
            ColorScheme::LightDark => prefers_dark,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            ColorScheme::Normal => "normal",
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
            ColorScheme::LightDark => "light dark",
        }
    }
}

keyword_enum!(
    /// `resize`: a user-draggable grip on the bottom-right corner (horizontal-tb writing).
    Resize { None => "none", Both => "both", Horizontal => "horizontal", Vertical => "vertical", Block => "block", Inline => "inline" } default None);
impl Resize {
    /// (width, height) the grip changes.
    pub fn axes(self) -> (bool, bool) {
        match self {
            Resize::None => (false, false),
            Resize::Both => (true, true),
            Resize::Horizontal | Resize::Inline => (true, false),
            Resize::Vertical | Resize::Block => (false, true),
        }
    }
}
keyword_enum!(
    /// `mix-blend-mode` / `background-blend-mode`, plus two compositing operators the
    /// painter uses internally (`source-in` for `background-clip: text`, `destination-out`
    /// for `-webkit-text-stroke`), which the properties do not accept.
    BlendMode {
        Normal => "normal", Multiply => "multiply", Screen => "screen", Overlay => "overlay",
        Darken => "darken", Lighten => "lighten", ColorDodge => "color-dodge", ColorBurn => "color-burn",
        HardLight => "hard-light", SoftLight => "soft-light", Difference => "difference", Exclusion => "exclusion",
        Hue => "hue", Saturation => "saturation", Color => "color", Luminosity => "luminosity",
        PlusLighter => "plus-lighter", SourceIn => "source-in", DestinationOut => "destination-out"
    } default Normal);
impl BlendMode {
    /// A mode CSS accepts for `mix-blend-mode`/`background-blend-mode`.
    pub fn parse_css(v: &str) -> Option<BlendMode> {
        BlendMode::parse(v).filter(|m| !matches!(m, BlendMode::SourceIn | BlendMode::DestinationOut))
    }
    /// The blend reads the pixels already painted beneath the layer.
    pub fn reads_backdrop(self) -> bool {
        !matches!(self, BlendMode::Normal | BlendMode::SourceIn | BlendMode::DestinationOut)
    }
    /// Shader code (1..=16) for backdrop-reading modes; 0 otherwise.
    pub fn code(self) -> u32 {
        if self.reads_backdrop() { self as u32 } else { 0 }
    }
}
keyword_enum!(
    /// `background-clip`: the box a background layer is painted within, or `text` for the
    /// glyphs of the element's text.
    BackgroundClip { BorderBox => "border-box", PaddingBox => "padding-box", ContentBox => "content-box", Text => "text" } default BorderBox);
keyword_enum!(
    /// `vertical-align` keywords (lengths and percentages are treated as `baseline`).
    VerticalAlign {
        Baseline => "baseline", Top => "top", Middle => "middle", Bottom => "bottom",
        TextTop => "text-top", TextBottom => "text-bottom", Sub => "sub", Super => "super"
    } default Baseline);
keyword_enum!(
    /// `overflow-wrap`: `anywhere` lets long words break at min-content too.
    OverflowWrap { Normal => "normal", BreakWord => "break-word", Anywhere => "anywhere" } default Normal);
keyword_enum!(
    /// `hyphens`.
    Hyphens { None => "none", Manual => "manual", Auto => "auto" } default Manual);
keyword_enum!(
    /// `text-wrap-style`: how wrapped lines are balanced.
    TextWrapStyle { Auto => "auto", Balance => "balance", Pretty => "pretty", Stable => "stable" } default Auto);

keyword_enum!(Display {
    None => "none", Block => "block", Inline => "inline", InlineBlock => "inline-block",
    Flex => "flex", InlineFlex => "inline-flex", Grid => "grid", InlineGrid => "inline-grid", Contents => "contents",
    Table => "table", InlineTable => "inline-table", TableCaption => "table-caption",
    TableColumnGroup => "table-column-group", TableColumn => "table-column",
    TableHeaderGroup => "table-header-group", TableRowGroup => "table-row-group",
    TableFooterGroup => "table-footer-group", TableRow => "table-row", TableCell => "table-cell",
    ListItem => "list-item",
} default Inline);
keyword_enum!(Position {
    Static => "static", Relative => "relative", Absolute => "absolute", Fixed => "fixed", Sticky => "sticky",
} default Static);
keyword_enum!(FlexDirection {
    Row => "row", RowReverse => "row-reverse", Column => "column", ColumnReverse => "column-reverse",
} default Row);
keyword_enum!(FlexWrap { NoWrap => "nowrap", Wrap => "wrap", WrapReverse => "wrap-reverse" } default NoWrap);
keyword_enum!(TableLayout { Auto => "auto", Fixed => "fixed" } default Auto);
keyword_enum!(Align {
    Auto => "auto", Normal => "normal", Start => "start", End => "end", FlexStart => "flex-start", FlexEnd => "flex-end",
    Center => "center", Stretch => "stretch", Baseline => "baseline", SpaceBetween => "space-between",
    SpaceAround => "space-around", SpaceEvenly => "space-evenly",
} default Auto);
keyword_enum!(Overflow {
    Visible => "visible", Hidden => "hidden", Scroll => "scroll", Auto => "auto", Clip => "clip",
} default Visible);
keyword_enum!(TextAlign {
    Left => "left", Right => "right", Center => "center", Justify => "justify", Start => "start", End => "end",
} default Left);
keyword_enum!(WhiteSpace {
    Normal => "normal", NoWrap => "nowrap", Pre => "pre", PreWrap => "pre-wrap", PreLine => "pre-line",
} default Normal);
keyword_enum!(WordBreak {
    Normal => "normal", BreakAll => "break-all", KeepAll => "keep-all",
} default Normal);
keyword_enum!(ContainerType {
    Normal => "normal", InlineSize => "inline-size", Size => "size",
} default Normal);
keyword_enum!(FontStyle { Normal => "normal", Italic => "italic", Oblique => "oblique" } default Normal);
keyword_enum!(BoxSizing { ContentBox => "content-box", BorderBox => "border-box" } default ContentBox);
keyword_enum!(Visibility { Visible => "visible", Hidden => "hidden", Collapse => "collapse" } default Visible);
keyword_enum!(PointerEvents { Auto => "auto", None => "none" } default Auto);
keyword_enum!(TextTransform {
    None => "none", Uppercase => "uppercase", Lowercase => "lowercase", Capitalize => "capitalize",
} default None);
keyword_enum!(BorderStyle {
    None => "none", Hidden => "hidden", Solid => "solid", Dashed => "dashed", Dotted => "dotted", Double => "double",
    Groove => "groove", Ridge => "ridge", Inset => "inset", Outset => "outset", Auto => "auto",
} default None);
keyword_enum!(ObjectFit {
    Fill => "fill", Contain => "contain", Cover => "cover", None => "none", ScaleDown => "scale-down",
} default Fill);
keyword_enum!(Cursor {
    Auto => "auto", Default => "default", Pointer => "pointer", Text => "text", Move => "move",
    NotAllowed => "not-allowed", Grab => "grab", Grabbing => "grabbing", Crosshair => "crosshair",
    Wait => "wait", Help => "help", ColResize => "col-resize", RowResize => "row-resize",
    EwResize => "ew-resize", NsResize => "ns-resize", NwseResize => "nwse-resize", NeswResize => "nesw-resize",
    ZoomIn => "zoom-in", ZoomOut => "zoom-out", Progress => "progress", Copy => "copy", None => "none",
} default Auto);
keyword_enum!(GridAutoFlow {
    Row => "row", Column => "column", RowDense => "row dense", ColumnDense => "column dense",
} default Row);
keyword_enum!(BackgroundRepeat {
    Repeat => "repeat", NoRepeat => "no-repeat", RepeatX => "repeat-x", RepeatY => "repeat-y",
} default Repeat);
keyword_enum!(UserSelect { Auto => "auto", None => "none", Text => "text", All => "all" } default Auto);
keyword_enum!(Float { None => "none", Left => "left", Right => "right" } default None);
keyword_enum!(Clear { None => "none", Left => "left", Right => "right", Both => "both" } default None);

/// OpenType feature settings, one list per property so each cascades on its own.
/// Applied in order: ligatures, numeric, caps, kerning, then `font-feature-settings`.
#[derive(Debug, Clone, PartialEq, Default, Hash)]
pub struct FontFeatureSet {
    pub ligatures: Vec<([u8; 4], u32)>,
    pub numeric: Vec<([u8; 4], u32)>,
    pub caps: Vec<([u8; 4], u32)>,
    pub kerning: Vec<([u8; 4], u32)>,
    pub settings: Vec<([u8; 4], u32)>,
}

impl FontFeatureSet {
    pub fn is_empty(&self) -> bool {
        self.ligatures.is_empty() && self.numeric.is_empty() && self.caps.is_empty() && self.kerning.is_empty() && self.settings.is_empty()
    }
    /// Every feature in application order (later entries win).
    pub fn all(&self) -> impl Iterator<Item = &([u8; 4], u32)> {
        self.ligatures.iter().chain(&self.numeric).chain(&self.caps).chain(&self.kerning).chain(&self.settings)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextDecoration {
    pub underline: bool,
    pub line_through: bool,
    pub overline: bool,
    /// `text-decoration-color`; `None` is `currentcolor`.
    pub color: Option<Color>,
    /// `text-decoration-style`.
    pub style: DecorationStyle,
    /// `text-decoration-thickness`: `None` is `auto`; a percentage is of the font size.
    pub thickness: Option<Dim>,
}

keyword_enum!(
    /// `text-decoration-style`.
    DecorationStyle { Solid => "solid", Double => "double", Dotted => "dotted", Dashed => "dashed", Wavy => "wavy" } default Solid);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Px(f32),
}

impl LineHeight {
    pub fn resolve(self, font_size: f32) -> f32 {
        match self {
            LineHeight::Normal => font_size * 1.2,
            LineHeight::Number(n) => font_size * n,
            LineHeight::Px(p) => p,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TrackSize {
    Auto,
    Px(f32),
    Percent(f32),
    Fr(f32),
    MinContent,
    MaxContent,
    MinMax(Box<TrackSize>, Box<TrackSize>),
    FitContent(f32),
    /// A mixed `calc()`/`min()`/`max()`/`clamp()` length, resolved against the grid container's
    /// content box in layout's second pass.
    Calc(crate::values::Dim),
}

impl TrackSize {
    /// True when this track (or a `minmax()` bound) needs the container size to resolve.
    pub fn has_calc(&self) -> bool {
        match self {
            TrackSize::Calc(_) => true,
            TrackSize::MinMax(a, b) => a.has_calc() || b.has_calc(),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RepeatCount {
    Count(u16),
    AutoFill,
    AutoFit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TrackItem {
    Single(TrackSize),
    Repeat(RepeatCount, Vec<TrackSize>),
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum GridLine {
    #[default]
    Auto,
    Line(i16),
    Span(u16),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub inset: bool,
}

/// A single `filter` / `backdrop-filter` function.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilterOp {
    /// `blur(<length>)`: radius in px.
    Blur(f32),
    /// `brightness(<number> | <percentage>)`: 1 = unchanged.
    Brightness(f32),
    /// `grayscale(<number> | <percentage>)`: 1 = fully desaturated.
    Grayscale(f32),
    /// `contrast()`: 1 = unchanged, 0 = flat grey.
    Contrast(f32),
    /// `saturate()`: 1 = unchanged, 0 = grey, >1 = more vivid.
    Saturate(f32),
    /// `hue-rotate(<angle>)`, radians.
    HueRotate(f32),
    /// `invert()`: 0..1.
    Invert(f32),
    /// `sepia()`: 0..1.
    Sepia(f32),
    /// `opacity()`: 0..1, multiplies alpha.
    Opacity(f32),
    /// `drop-shadow()`: the content's alpha, offset, blurred (Gaussian `sigma` in px, half the
    /// blur radius) and painted in `color` beneath the content.
    DropShadow { dx: f32, dy: f32, sigma: f32, color: crate::Color },
}

impl FilterOp {
    /// True when this op visibly changes rendering (lets paint skip no-op lists).
    pub fn is_noop(self) -> bool {
        match self {
            FilterOp::Blur(r) => r <= 0.0,
            FilterOp::Brightness(b) | FilterOp::Contrast(b) | FilterOp::Saturate(b) => (b - 1.0).abs() < 1e-6,
            FilterOp::Opacity(o) => (o - 1.0).abs() < 1e-6,
            FilterOp::Grayscale(x) | FilterOp::Invert(x) | FilterOp::Sepia(x) => x <= 0.0,
            FilterOp::HueRotate(a) => a.abs() < 1e-6,
            FilterOp::DropShadow { color, .. } => color.a <= 0.0,
        }
    }

    /// True for the ops the flat per-instance path folds exactly (grayscale, brightness).
    /// Every other visible op needs an offscreen layer (blur reads neighbours; the colour
    /// matrix ops with offsets need unpremultiplied colour).
    pub fn is_instance_foldable(self) -> bool {
        matches!(self, FilterOp::Brightness(_) | FilterOp::Grayscale(_)) || self.is_noop()
    }
}

/// Fold the pointwise ops of a filter list into one colour matrix (CSS Filter Effects 1),
/// applied to unpremultiplied colour: `rgb' = M * rgb + offset`, `a' = a * alpha`.
/// Rows are `[m0, m1, m2, offset]` for r, g, b; the fourth row is `[alpha, 0, 0, 0]`.
pub fn filter_color_matrix(ops: &[FilterOp]) -> [[f32; 4]; 4] {
    let mut m = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]];
    // Apply `op` after the current matrix: new = op ∘ m.
    let then = |m: &mut [[f32; 4]; 4], a: [[f32; 3]; 3], off: [f32; 3]| {
        let mut out = *m;
        for i in 0..3 {
            for j in 0..4 {
                let mut v = a[i][0] * m[0][j] + a[i][1] * m[1][j] + a[i][2] * m[2][j];
                if j == 3 {
                    v += off[i];
                }
                out[i][j] = v;
            }
        }
        *m = out;
    };
    let sat = |s: f32| {
        [
            [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s],
            [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s],
        ]
    };
    for op in ops {
        match *op {
            FilterOp::Blur(_) | FilterOp::DropShadow { .. } => {}
            FilterOp::Brightness(b) => then(&mut m, [[b, 0.0, 0.0], [0.0, b, 0.0], [0.0, 0.0, b]], [0.0; 3]),
            FilterOp::Contrast(c) => {
                let o = 0.5 - 0.5 * c;
                then(&mut m, [[c, 0.0, 0.0], [0.0, c, 0.0], [0.0, 0.0, c]], [o; 3])
            }
            FilterOp::Saturate(s) => then(&mut m, sat(s), [0.0; 3]),
            FilterOp::Grayscale(g) => then(&mut m, sat(1.0 - g.clamp(0.0, 1.0)), [0.0; 3]),
            FilterOp::Sepia(x) => {
                let k = 1.0 - x.clamp(0.0, 1.0);
                then(
                    &mut m,
                    [
                        [0.393 + 0.607 * k, 0.769 - 0.769 * k, 0.189 - 0.189 * k],
                        [0.349 - 0.349 * k, 0.686 + 0.314 * k, 0.168 - 0.168 * k],
                        [0.272 - 0.272 * k, 0.534 - 0.534 * k, 0.131 + 0.869 * k],
                    ],
                    [0.0; 3],
                )
            }
            FilterOp::HueRotate(a) => {
                let (c, s) = (a.cos(), a.sin());
                then(
                    &mut m,
                    [
                        [0.213 + c * 0.787 - s * 0.213, 0.715 - c * 0.715 - s * 0.715, 0.072 - c * 0.072 + s * 0.928],
                        [0.213 - c * 0.213 + s * 0.143, 0.715 + c * 0.285 + s * 0.140, 0.072 - c * 0.072 - s * 0.283],
                        [0.213 - c * 0.213 - s * 0.787, 0.715 - c * 0.715 + s * 0.715, 0.072 + c * 0.928 + s * 0.072],
                    ],
                    [0.0; 3],
                )
            }
            FilterOp::Invert(x) => {
                let x = x.clamp(0.0, 1.0);
                let k = 1.0 - 2.0 * x;
                then(&mut m, [[k, 0.0, 0.0], [0.0, k, 0.0], [0.0, 0.0, k]], [x; 3])
            }
            FilterOp::Opacity(o) => m[3][0] *= o.clamp(0.0, 1.0),
        }
    }
    m
}

/// `clip-path` (approved subset: basic shapes; `none` disables clipping).
#[derive(Debug, Clone, PartialEq)]
pub enum ClipPath {
    None,
    /// `inset(top right bottom left)` offsets from the border box (`round` is accepted and ignored).
    Inset { top: Dim, right: Dim, bottom: Dim, left: Dim },
    /// `circle(<r> [at <cx> <cy>])`; centre defaults to 50%/50%.
    Circle { r: Dim, cx: Dim, cy: Dim },
    /// `ellipse(<rx> <ry> [at <cx> <cy>])`; centre defaults to 50%/50%.
    Ellipse { rx: Dim, ry: Dim, cx: Dim, cy: Dim },
    /// `polygon(<x1> <y1>, ...)` in px/`%` pairs. Paint culls to the bounding box;
    /// per-pixel polygon clipping is a documented gap (needs an offscreen pass).
    Polygon(Vec<(Dim, Dim)>),
}

impl Default for ClipPath {
    fn default() -> Self {
        ClipPath::None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GradientStop {
    pub color: Color,
    /// Position along the gradient line as a fraction (None → fixed up at paint time).
    /// For conic gradients this is a fraction of a full turn.
    pub pos: Option<f32>,
    /// Position as an absolute length in px, resolved against the gradient length at paint
    /// time (linear/radial only). Takes precedence over `pos` when set.
    pub px: Option<f32>,
}

/// `radial-gradient()` ending-shape size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RadialSize {
    ClosestSide,
    ClosestCorner,
    FarthestSide,
    FarthestCorner,
    /// Explicit radii (a circle repeats the first).
    Explicit(Dim, Dim),
}

keyword_enum!(
    /// `border-image-repeat`: how edge (and middle) slices fill their regions.
    BorderImageRepeat { Stretch => "stretch", Repeat => "repeat", Round => "round", Space => "space" } default Stretch);

/// A `border-image-slice` / `-width` / `-outset` component.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BorderImageValue {
    /// A bare number: image pixels for slices, multiples of `border-width` for widths and outsets.
    Number(f32),
    /// A length or percentage.
    Dim(Dim),
    /// `auto` (widths only): the slice's own size.
    Auto,
}

/// `border-image`: a nine-slice image drawn in place of the border's styles.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderImage {
    pub source: Option<BackgroundImage>,
    /// top, right, bottom, left.
    pub slice: [BorderImageValue; 4],
    /// `fill`: the middle slice paints over the background too.
    pub fill: bool,
    pub width: [BorderImageValue; 4],
    pub outset: [BorderImageValue; 4],
    /// (horizontal, vertical).
    pub repeat: [BorderImageRepeat; 2],
}

impl Default for BorderImage {
    fn default() -> Self {
        BorderImage {
            source: None,
            slice: [BorderImageValue::Dim(Dim::Percent(100.0)); 4],
            fill: false,
            width: [BorderImageValue::Number(1.0); 4],
            outset: [BorderImageValue::Number(0.0); 4],
            repeat: [BorderImageRepeat::Stretch; 2],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackgroundImage {
    /// Angle in radians, CSS convention (0 = to top, clockwise). `corner` is set for the
    /// `to <x> <y>` keyword forms, whose angle depends on the box's aspect ratio:
    /// `[x, y]` with x = -1 left / 1 right, y = -1 top / 1 bottom.
    LinearGradient { angle: f32, stops: Vec<GradientStop>, repeating: bool, corner: Option<[i8; 2]> },
    RadialGradient { stops: Vec<GradientStop>, circle: bool, size: RadialSize, center: (Dim, Dim), repeating: bool },
    /// `from` in radians (0 = up, clockwise); stop positions are fractions of a turn.
    ConicGradient { stops: Vec<GradientStop>, from: f32, center: (Dim, Dim), repeating: bool },
    Url(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BackgroundSize {
    Auto,
    Cover,
    Contain,
    Explicit(Dim, Dim),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransformOp {
    Translate(Dim, Dim),
    Scale(f32, f32),
    /// Radians.
    Rotate(f32),
    Skew(f32, f32),
    Matrix([f32; 6]),
    /// `translate3d()` / `translateZ()`: x, y and a z length in px.
    Translate3d(Dim, Dim, f32),
    Scale3d(f32, f32, f32),
    /// `rotate3d()` / `rotateX()` / `rotateY()`: axis (x, y, z) and radians.
    Rotate3d(f32, f32, f32, f32),
    /// `perspective()`: distance in px (`none`/0 is no perspective).
    Perspective(f32),
    /// `matrix3d()`, column-major as written in CSS.
    Matrix3d([f32; 16]),
}

impl TransformOp {
    /// True for functions that leave the 2D plane (or project it).
    pub fn is_3d(&self) -> bool {
        match self {
            TransformOp::Translate3d(_, _, z) => *z != 0.0,
            TransformOp::Scale3d(_, _, z) => *z != 1.0,
            TransformOp::Rotate3d(x, y, _, a) => *a != 0.0 && (*x != 0.0 || *y != 0.0),
            TransformOp::Perspective(d) => *d > 0.0,
            TransformOp::Matrix3d(_) => true,
            _ => false,
        }
    }
}

keyword_enum!(
    /// `backface-visibility`.
    BackfaceVisibility { Visible => "visible", Hidden => "hidden" } default Visible);

/// `animation-timeline` for one animation. Axes: 0 block, 1 inline, 2 x, 3 y.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum AnimTimeline {
    /// The document timeline (time-driven).
    #[default]
    Auto,
    None,
    /// `scroll(<scroller> <axis>)`; scroller 0 nearest, 1 root, 2 self.
    Scroll { source: u8, axis: u8 },
    /// `view(<axis> <inset>)`: the element's visibility in its nearest scroller.
    View { axis: u8, inset: [Dim; 2] },
    /// A `scroll-timeline-name` or `view-timeline-name`.
    Named(String),
}

/// One end of an `animation-range`: a named timeline range and an offset into it.
/// Names: 0 normal, 1 cover, 2 contain, 3 entry, 4 exit, 5 entry-crossing, 6 exit-crossing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RangePoint {
    pub name: u8,
    pub offset: Dim,
}

impl RangePoint {
    pub const START: RangePoint = RangePoint { name: 0, offset: Dim::Percent(0.0) };
    pub const END: RangePoint = RangePoint { name: 0, offset: Dim::Percent(100.0) };
}

/// A timeline axis keyword: 0 block, 1 inline, 2 x, 3 y.
pub fn parse_timeline_axis(k: &str) -> Option<u8> {
    Some(match k.trim().to_ascii_lowercase().as_str() {
        "block" | "vertical" => 0,
        "inline" | "horizontal" => 1,
        "x" => 2,
        "y" => 3,
        _ => return None,
    })
}

/// A named timeline range: 1 cover … 6 exit-crossing (0 is `normal`).
pub fn parse_range_name(k: &str) -> Option<u8> {
    Some(match k.trim().to_ascii_lowercase().as_str() {
        "normal" => 0,
        "cover" => 1,
        "contain" => 2,
        "entry" => 3,
        "exit" => 4,
        "entry-crossing" => 5,
        "exit-crossing" => 6,
        _ => return None,
    })
}

/// One region choice on one axis of the `position-area` grid around an anchor.
pub mod anchor_region {
    pub const START: u8 = 0;
    pub const CENTER: u8 = 1;
    pub const END: u8 = 2;
    /// The start and centre cells: the box ends at the anchor's end edge.
    pub const SPAN_START: u8 = 3;
    /// The centre and end cells: the box starts at the anchor's start edge.
    pub const SPAN_END: u8 = 4;
    pub const ALL: u8 = 5;

    /// The region on the other side of the anchor.
    pub fn flip(r: u8) -> u8 {
        match r {
            START => END,
            END => START,
            SPAN_START => SPAN_END,
            SPAN_END => SPAN_START,
            r => r,
        }
    }
}

/// One `position-try-fallbacks` option: flips of the box's own placement and/or a
/// replacement `position-area`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AnchorTry {
    pub flip_x: bool,
    pub flip_y: bool,
    pub area: Option<(u8, u8)>,
}

/// Parse a `position-area` value into (horizontal, vertical) [`anchor_region`]s.
pub fn parse_position_area(v: &str) -> Option<(u8, u8)> {
    use anchor_region::*;
    // (axis: 0 horizontal / 1 vertical / 2 either, region)
    fn kw(k: &str) -> Option<(u8, u8)> {
        Some(match k {
            "left" | "x-start" | "inline-start" | "self-inline-start" | "x-self-start" => (0, START),
            "right" | "x-end" | "inline-end" | "self-inline-end" | "x-self-end" => (0, END),
            "span-left" | "span-x-start" | "span-inline-start" => (0, SPAN_START),
            "span-right" | "span-x-end" | "span-inline-end" => (0, SPAN_END),
            "top" | "y-start" | "block-start" | "self-block-start" | "y-self-start" => (1, START),
            "bottom" | "y-end" | "block-end" | "self-block-end" | "y-self-end" => (1, END),
            "span-top" | "span-y-start" | "span-block-start" => (1, SPAN_START),
            "span-bottom" | "span-y-end" | "span-block-end" => (1, SPAN_END),
            "center" => (2, CENTER),
            "span-all" => (2, ALL),
            "start" | "self-start" => (3, START),
            "end" | "self-end" => (3, END),
            "span-start" | "span-self-start" => (3, SPAN_START),
            "span-end" | "span-self-end" => (3, SPAN_END),
            _ => return None,
        })
    }
    let toks: Vec<String> = v.split_whitespace().map(|t| t.to_ascii_lowercase()).collect();
    match toks.as_slice() {
        [a] => {
            let (ax, r) = kw(a)?;
            Some(match ax {
                0 => (r, ALL),
                1 => (ALL, r),
                // A single logical or shared keyword applies to both axes.
                _ => (r, r),
            })
        }
        [a, b] => {
            let (aa, ra) = kw(a)?;
            let (ab, rb) = kw(b)?;
            // Logical pairs read block then inline; physical keywords say their own axis.
            let (x, y) = match (aa, ab) {
                (0, 1) | (0, 2) | (2, 1) => (ra, rb),
                (1, 0) | (1, 2) | (2, 0) => (rb, ra),
                (0, 0) | (1, 1) => return None,
                _ => (rb, ra),
            };
            Some((x, y))
        }
        _ => None,
    }
}
keyword_enum!(
    /// `transform-style`: `preserve-3d` keeps children in their parent's 3D space.
    TransformStyle { Flat => "flat", Preserve3d => "preserve-3d" } default Flat);

#[derive(Debug, Clone, PartialEq)]
pub struct TimingFunction {
    pub kind: TimingKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TimingKind {
    CubicBezier(f32, f32, f32, f32),
    Steps(u32, bool),
    Linear,
}

impl TimingFunction {
    pub fn ease() -> Self {
        TimingFunction { kind: TimingKind::CubicBezier(0.25, 0.1, 0.25, 1.0) }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    /// Property name or `all`.
    pub property: String,
    pub duration: f32,
    pub delay: f32,
    pub timing: TimingFunction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationDirection {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillMode {
    None,
    Forwards,
    Backwards,
    Both,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AnimationSpec {
    pub name: String,
    pub duration: f32,
    pub delay: f32,
    pub timing: TimingFunction,
    /// `f32::INFINITY` for `infinite`.
    pub iterations: f32,
    pub direction: AnimationDirection,
    pub fill: FillMode,
}

/// `writing-mode`. Text and box layout stay horizontal; the vertical values orient range inputs
/// and select the logical axes of `inline-size`, `block-size`, `cqi` and `cqb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WritingMode {
    #[default]
    HorizontalTb,
    VerticalRl,
    VerticalLr,
}

impl WritingMode {
    pub fn is_vertical(self) -> bool {
        self != Self::HorizontalTb
    }
}

/// `direction`. Currently orients range inputs only (text direction comes from the bidi algorithm).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ComputedStyle {
    pub writing_mode: WritingMode,
    pub direction: Direction,
    // box tree
    pub display: Display,
    pub position: Position,
    pub inset: [Dim; 4], // top right bottom left
    pub z_index: Option<i32>,
    /// `float: left | right | none`. Layout effect: floated boxes are pinned to the
    /// inline-start/end edge of their containing block (explicit widths only; auto-width
    /// floats size like blocks) and do not wrap inline content around themselves.
    pub float: Float,
    /// `clear: left | right | both | none`. Cleared boxes start below preceding floats
    /// in the same containing block (post-layout adjustment; see `rendrix-core`).
    pub clear: Clear,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub box_sizing: BoxSizing,
    pub visibility: Visibility,
    pub opacity: f32,
    pub pointer_events: PointerEvents,
    pub cursor: Cursor,
    pub user_select: UserSelect,
    /// `touch-action` as a bitmask: 1 = pan-x, 2 = pan-y, 4 = pinch-zoom (7 = auto/manipulation, 0 = none). Not inherited; effective value is the intersection along the ancestor chain.
    pub touch_action: u8,

    // sizing
    pub width: Dim,
    pub height: Dim,
    pub min_width: Dim,
    pub min_height: Dim,
    pub max_width: Dim,
    pub max_height: Dim,
    pub aspect_ratio: Option<f32>,
    pub margin: [Dim; 4],
    pub padding: [Dim; 4],
    pub border_width: [f32; 4],
    pub border_style: [BorderStyle; 4],
    pub border_color: [Color; 4],
    /// Corner radii (top-left, top-right, bottom-right, bottom-left).
    pub border_radius: [Dim; 4],
    pub outline_width: f32,
    pub outline_color: Color,
    pub outline_offset: f32,

    // flex
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: Dim,
    pub order: i32,
    pub align_items: Align,
    pub align_self: Align,
    pub align_content: Align,
    pub justify_content: Align,
    pub justify_items: Align,
    pub justify_self: Align,
    pub row_gap: Dim,
    pub column_gap: Dim,
    /// Multi-column basics (`column-count`, `column-width`, `columns`). A container with
    /// `column-count > 1` (or an explicit `column-width` that yields > 1 column) lays its
    /// children out in N equal columns (grid-backed; no balancing, no spanners, fills rows).
    pub column_count: Option<u16>,
    pub column_width: Dim,
    /// `column-span: all` pulls a child across every column; `none` (default) keeps it in one.
    pub column_span_all: bool,
    /// `table-layout: fixed` takes column widths from the declarations only (no content sizing).
    pub table_layout: TableLayout,

    // grid
    pub grid_template_columns: Vec<TrackItem>,
    pub grid_template_rows: Vec<TrackItem>,
    /// `grid-template-areas` as rows of area names (`.` = empty cell).
    pub grid_template_areas: Vec<Vec<String>>,
    pub grid_auto_columns: Vec<TrackSize>,
    pub grid_auto_rows: Vec<TrackSize>,
    pub grid_auto_flow: GridAutoFlow,
    pub grid_column: (GridLine, GridLine),
    pub grid_row: (GridLine, GridLine),
    /// `grid-area: <name>` placement (explicit `row / column` goes to grid_row/grid_column).
    pub grid_area: Option<String>,

    // paint
    pub color: Color,
    pub background_color: Color,
    pub background_images: Vec<BackgroundImage>,
    /// Per-layer `background-size` / `-repeat` / `-position`; layer `i` uses entry
    /// `i % len` (CSS repeats the lists to match the number of images).
    pub background_size: Vec<BackgroundSize>,
    pub background_repeat: Vec<BackgroundRepeat>,
    pub background_position: Vec<(Dim, Dim)>,
    pub box_shadow: Vec<Shadow>,
    pub text_shadow: Vec<Shadow>,
    pub filter: Vec<FilterOp>,
    pub backdrop_filter: Vec<FilterOp>,
    pub shape_outside: ClipPath,
    pub shape_image: Option<String>,
    pub shape_image_threshold: f32,
    pub clip_path: ClipPath,
    /// `mask-image: url(...)` (alpha masking; see paint). `None` = no mask.
    pub mask_image: Option<String>,
    pub transform: Vec<TransformOp>,
    pub transform_origin: (Dim, Dim),
    pub object_fit: ObjectFit,
    /// `content` for generated boxes (::before/::after).
    pub content: Option<String>,

    // text (inherited)
    pub font_family: Arc<[String]>,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_style: FontStyle,
    pub line_height: LineHeight,
    pub letter_spacing: f32,
    pub word_spacing: f32,
    pub text_align: TextAlign,
    pub text_decoration: TextDecoration,
    pub text_transform: TextTransform,
    pub white_space: WhiteSpace,
    pub word_break: WordBreak,
    /// `text-wrap-style` (also set by the `text-wrap` shorthand). Inherited.
    pub text_wrap_style: TextWrapStyle,
    /// `border-collapse` (tables). Inherited.
    pub border_collapse: BorderCollapse,
    /// `border-spacing` horizontal, vertical in px (separated tables). Inherited.
    pub border_spacing: [f32; 2],
    /// `mask-repeat`.
    pub mask_repeat: BackgroundRepeat,
    /// `mask-position`.
    pub mask_position: (Dim, Dim),
    /// `mask-size`.
    pub mask_size: BackgroundSize,
    /// `mask-image` as a gradient (a `url()` mask is `mask_image`).
    pub mask_gradient: Option<BackgroundImage>,
    /// `font-variation-settings`: variable-font axis values (tag, value). Inherited.
    pub font_variations: Vec<([u8; 4], f32)>,
    /// `view-transition-name`: elements captured and morphed separately in a view transition (`auto` keys on the element).
    pub view_transition_name: Option<String>,
    /// `scroll-padding` (top, right, bottom, left); `auto` is 0.
    pub scroll_padding: [Dim; 4],
    /// `scroll-margin` (top, right, bottom, left) in px.
    pub scroll_margin: [f32; 4],
    /// `scroll-snap-stop: always`.
    pub scroll_snap_stop: bool,
    /// `scroll-snap-align` (block, inline): 0 none, 1 start, 2 center, 3 end.
    pub scroll_snap_align: (u8, u8),
    /// `scroll-snap-type`: (axis 1 = x, 2 = y, 3 = both; mandatory).
    pub scroll_snap_type: Option<(u8, bool)>,
    /// `view-timeline`: named timelines (name, axis) this subject drives.
    pub view_timeline: Vec<(String, u8)>,
    /// `scroll-timeline`: named timelines (name, axis) this scroller drives.
    pub scroll_timeline: Vec<(String, u8)>,
    /// `animation-range` start and end, one per animation (cycled).
    pub animation_range: Vec<(RangePoint, RangePoint)>,
    /// `animation-timeline`, one per animation (cycled).
    pub animation_timeline: Vec<AnimTimeline>,
    /// Inset (0..4 = top, right, bottom, left) and size (4 = width, 5 = height) values that use `anchor()` or `anchor-size()`, kept as text and resolved after layout.
    pub anchor_exprs: Vec<(u8, String)>,
    /// `position-try-fallbacks`: placements tried in order when the box overflows the viewport.
    pub position_try: Vec<AnchorTry>,
    /// `position-area`: (horizontal, vertical) regions of the 3x3 grid around the anchor, see [`AnchorRegion`].
    pub position_area: Option<(u8, u8)>,
    /// `position-anchor`: the default anchor for `anchor()` and `position-area`.
    pub position_anchor: Option<String>,
    /// `anchor-name`: the names this box is an anchor for.
    pub anchor_name: Vec<String>,
    /// `transform-style`.
    pub transform_style: TransformStyle,
    /// `backface-visibility`.
    pub backface_visibility: BackfaceVisibility,
    /// `perspective-origin`.
    pub perspective_origin: (Dim, Dim),
    /// `perspective`: the 3D viewing distance for this box's children.
    pub perspective: Option<f32>,
    /// `counter-set`.
    pub counter_set: Vec<(String, i32)>,
    /// `counter-increment`.
    pub counter_increment: Vec<(String, i32)>,
    /// `counter-reset`.
    pub counter_reset: Vec<(String, i32)>,
    /// `object-position`: where a replaced element's picture sits in its box.
    pub object_position: (Dim, Dim),
    /// `text-indent`: first-line indent (lengths; percentages need the line width and resolve to 0).
    pub text_indent: Dim,
    /// `scale`.
    pub scale: Vec<TransformOp>,
    /// `rotate`.
    pub rotate: Vec<TransformOp>,
    pub offset_path: Option<Arc<MotionPath>>,
    pub offset_distance: Dim,
    /// Follow the tangent plus an angle, or use an absolute angle.
    pub offset_rotate: (bool, f32),
    /// `translate` (applied before `rotate`, `scale` and `transform`).
    pub translate: Vec<TransformOp>,
    /// `border-image` and its longhands.
    pub border_image: BorderImage,
    /// The `L` of `width: fit-content(L)`: shrink-to-fit capped at `L` (never below min-content).
    pub fit_content_limit: Option<Dim>,
    /// `background-attachment`, one per layer.
    pub background_attachment: Vec<BackgroundAttachment>,
    /// `scrollbar-color`: (thumb, track).
    pub scrollbar_color: Option<(Color, Color)>,
    /// `scrollbar-width`.
    pub scrollbar_width: ScrollbarWidth,
    /// `appearance` (`-webkit-appearance`).
    pub appearance: Appearance,
    /// `scroll-behavior`.
    pub scroll_behavior: ScrollBehavior,
    /// `list-style-position`.
    pub list_style_position: ListStylePosition,
    /// `list-style-type`.
    pub list_style_type: ListStyleType,
    /// `hyphens`: `none` drops soft hyphens; `manual`/`auto` break at them. Inherited.
    pub hyphens: Hyphens,
    /// `overflow-wrap` / `word-wrap`. Inherited.
    pub overflow_wrap: OverflowWrap,
    /// `vertical-align`: placement of table-cell content and of inline-level boxes in their line.
    pub vertical_align: VerticalAlign,
    /// `outline-style`; `none` hides the outline.
    pub outline_style: BorderStyle,
    /// OpenType features from `font-feature-settings`, `font-variant-*` and `font-kerning`. Inherited.
    pub font_features: FontFeatureSet,
    /// `-webkit-text-stroke-color`; `None` is `currentcolor`. Inherited.
    pub text_stroke_color: Option<Color>,
    /// `-webkit-text-stroke-width` in px. Inherited.
    pub text_stroke_width: f32,
    /// `text-underline-offset`: distance of the underline below the baseline (`auto` = None; % of font size). Inherited.
    pub text_underline_offset: Option<Dim>,
    /// `-webkit-text-fill-color`: paints glyphs instead of `color` (decorations keep `color`). Inherited.
    pub text_fill_color: Option<Color>,
    /// `background-clip`, one per background layer (repeating); empty = `border-box`.
    pub background_clip: Vec<BackgroundClip>,
    /// `background-blend-mode`, one per background layer (repeating).
    pub background_blend_mode: Vec<BlendMode>,
    /// `isolation: isolate`: the element forms its own blending group.
    pub isolation: bool,
    /// `mix-blend-mode`: how the element's group blends with what is beneath it.
    pub mix_blend_mode: BlendMode,
    /// `resize`: which axes the user can drag the bottom-right grip along.
    pub resize: Resize,
    /// `accent-color` for checkboxes, radios and range sliders; `None` is `auto`. Inherited.
    pub accent_color: Option<Color>,
    /// `color-scheme`: which schemes the element supports; picks the side of `light-dark()`. Inherited.
    pub color_scheme: ColorScheme,
    pub text_overflow_ellipsis: bool,
    /// `-webkit-line-clamp`: maximum number of visible lines before an ellipsis.
    /// Only effective with `display: -webkit-box` / `-webkit-box-orient: vertical`
    /// semantics; we apply it whenever set and the content is clipped.
    pub line_clamp: Option<u32>,
    /// `container-type`: makes the box a query container for its descendants.
    pub container_type: ContainerType,
    /// `container-name`: name(s) matched by `@container <name>`.
    pub container_name: Option<String>,
    pub caret_color: Option<Color>,
    pub list_style_none: bool,

    // motion
    pub transitions: Vec<Transition>,
    pub animations: Vec<AnimationSpec>,

    /// Custom properties (inherited). Values are the raw token text.
    pub custom: Arc<BTreeMap<String, String>>,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        ComputedStyle {
            display: Display::Inline,
            position: Position::Static,
            inset: [Dim::Auto; 4],
            z_index: None,
            float: Float::None,
            clear: Clear::None,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            box_sizing: BoxSizing::ContentBox,
            visibility: Visibility::Visible,
            opacity: 1.0,
            pointer_events: PointerEvents::Auto,
            cursor: Cursor::Auto,
            user_select: UserSelect::Auto,
            touch_action: 7,
            width: Dim::Auto,
            height: Dim::Auto,
            min_width: Dim::Auto,
            min_height: Dim::Auto,
            max_width: Dim::Auto,
            max_height: Dim::Auto,
            aspect_ratio: None,
            margin: [Dim::Px(0.0); 4],
            padding: [Dim::Px(0.0); 4],
            border_width: [0.0; 4],
            border_style: [BorderStyle::None; 4],
            border_color: [Color::BLACK; 4],
            border_radius: [Dim::Px(0.0); 4],
            outline_width: 0.0,
            outline_color: Color::BLACK,
            outline_offset: 0.0,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Dim::Auto,
            order: 0,
            align_items: Align::Normal,
            align_self: Align::Auto,
            align_content: Align::Normal,
            justify_content: Align::Normal,
            justify_items: Align::Normal,
            justify_self: Align::Auto,
            row_gap: Dim::Px(0.0),
            column_gap: Dim::Px(0.0),
            column_count: None,
            column_width: Dim::Auto,
            column_span_all: false,
            table_layout: TableLayout::Auto,
            grid_template_columns: Vec::new(),
            grid_template_rows: Vec::new(),
            grid_template_areas: Vec::new(),
            grid_auto_columns: Vec::new(),
            grid_auto_rows: Vec::new(),
            grid_auto_flow: GridAutoFlow::Row,
            grid_column: (GridLine::Auto, GridLine::Auto),
            grid_row: (GridLine::Auto, GridLine::Auto),
            grid_area: None,
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            background_images: Vec::new(),
            background_size: vec![BackgroundSize::Auto],
            background_repeat: vec![BackgroundRepeat::Repeat],
            background_position: vec![(Dim::Percent(0.0), Dim::Percent(0.0))],
            box_shadow: Vec::new(),
            text_shadow: Vec::new(),
            filter: Vec::new(),
            backdrop_filter: Vec::new(),
            shape_outside: ClipPath::None,
            shape_image: None,
            shape_image_threshold: 0.0,
            clip_path: ClipPath::None,
            mask_image: None,
            transform: Vec::new(),
            transform_origin: (Dim::Percent(50.0), Dim::Percent(50.0)),
            object_fit: ObjectFit::Fill,
            content: None,
            font_family: Arc::from(vec!["sans-serif".to_string()]),
            font_size: 16.0,
            font_weight: 400,
            font_style: FontStyle::Normal,
            line_height: LineHeight::Normal,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            text_align: TextAlign::Start,
            writing_mode: WritingMode::HorizontalTb,
            direction: Direction::Ltr,
            text_decoration: TextDecoration::default(),
            text_transform: TextTransform::None,
            white_space: WhiteSpace::Normal,
            word_break: WordBreak::Normal,
            text_wrap_style: TextWrapStyle::Auto,
            border_collapse: BorderCollapse::Separate,
            border_spacing: [0.0, 0.0],
            mask_repeat: BackgroundRepeat::Repeat,
            mask_position: (Dim::Percent(0.0), Dim::Percent(0.0)),
            mask_size: BackgroundSize::Auto,
            mask_gradient: None,
            font_variations: Vec::new(),
            view_transition_name: None,
            scroll_padding: [Dim::Px(0.0); 4],
            scroll_margin: [0.0; 4],
            scroll_snap_stop: false,
            scroll_snap_align: (0, 0),
            scroll_snap_type: None,
            view_timeline: Vec::new(),
            scroll_timeline: Vec::new(),
            animation_range: Vec::new(),
            animation_timeline: Vec::new(),
            anchor_exprs: Vec::new(),
            position_try: Vec::new(),
            position_area: None,
            position_anchor: None,
            anchor_name: Vec::new(),
            transform_style: TransformStyle::Flat,
            backface_visibility: BackfaceVisibility::Visible,
            perspective_origin: (Dim::Percent(50.0), Dim::Percent(50.0)),
            perspective: None,
            counter_set: Vec::new(),
            counter_increment: Vec::new(),
            counter_reset: Vec::new(),
            object_position: (Dim::Percent(50.0), Dim::Percent(50.0)),
            text_indent: Dim::Px(0.0),
            scale: Vec::new(),
            rotate: Vec::new(),
            offset_path: None,
            offset_distance: Dim::Px(0.0),
            offset_rotate: (true, 0.0),
            translate: Vec::new(),
            border_image: BorderImage::default(),
            fit_content_limit: None,
            background_attachment: Vec::new(),
            scrollbar_color: None,
            scrollbar_width: ScrollbarWidth::Auto,
            appearance: Appearance::Auto,
            scroll_behavior: ScrollBehavior::Auto,
            list_style_position: ListStylePosition::Outside,
            list_style_type: ListStyleType::Disc,
            hyphens: Hyphens::Manual,
            overflow_wrap: OverflowWrap::Normal,
            vertical_align: VerticalAlign::Baseline,
            outline_style: BorderStyle::None,
            font_features: FontFeatureSet::default(),
            text_stroke_color: None,
            text_stroke_width: 0.0,
            text_underline_offset: None,
            text_fill_color: None,
            background_clip: Vec::new(),
            background_blend_mode: Vec::new(),
            isolation: false,
            mix_blend_mode: BlendMode::Normal,
            resize: Resize::None,
            accent_color: None,
            color_scheme: ColorScheme::Normal,
            text_overflow_ellipsis: false,
            line_clamp: None,
            container_type: ContainerType::Normal,
            container_name: None,
            caret_color: None,
            list_style_none: false,
            transitions: Vec::new(),
            animations: Vec::new(),
            custom: Arc::new(BTreeMap::new()),
        }
    }
}

impl ComputedStyle {
    /// Start a child's style: inherited properties carry over, everything else is initial.
    pub fn inherit_from(parent: &ComputedStyle) -> ComputedStyle {
        ComputedStyle {
            writing_mode: parent.writing_mode,
            direction: parent.direction,
            color: parent.color,
            font_family: parent.font_family.clone(),
            font_size: parent.font_size,
            font_weight: parent.font_weight,
            font_style: parent.font_style,
            line_height: parent.line_height,
            letter_spacing: parent.letter_spacing,
            word_spacing: parent.word_spacing,
            text_align: parent.text_align,
            text_transform: parent.text_transform,
            text_shadow: parent.text_shadow.clone(),
            white_space: parent.white_space,
            word_break: parent.word_break,
            text_wrap_style: parent.text_wrap_style,
            border_collapse: parent.border_collapse,
            border_spacing: parent.border_spacing,
            font_variations: parent.font_variations.clone(),
            text_indent: parent.text_indent.clone(),
            scrollbar_color: parent.scrollbar_color.clone(),
            list_style_position: parent.list_style_position.clone(),
            list_style_type: parent.list_style_type.clone(),
            hyphens: parent.hyphens.clone(),
            overflow_wrap: parent.overflow_wrap.clone(),
            font_features: parent.font_features.clone(),
            text_stroke_color: parent.text_stroke_color.clone(),
            text_stroke_width: parent.text_stroke_width.clone(),
            text_underline_offset: parent.text_underline_offset.clone(),
            text_fill_color: parent.text_fill_color.clone(),
            accent_color: parent.accent_color.clone(),
            color_scheme: parent.color_scheme.clone(),
            line_clamp: parent.line_clamp,
            visibility: parent.visibility,
            cursor: parent.cursor,
            caret_color: parent.caret_color,
            list_style_none: parent.list_style_none,
            pointer_events: parent.pointer_events,
            user_select: parent.user_select,
            custom: parent.custom.clone(),
            ..ComputedStyle::default()
        }
    }

    pub fn is_inline_level(&self) -> bool {
        matches!(self.display, Display::Inline)
    }

    pub fn is_out_of_flow(&self) -> bool {
        matches!(self.position, Position::Absolute | Position::Fixed)
    }

    pub fn has_transform(&self) -> bool {
        self.offset_path.is_some() || !self.transform.is_empty() || !self.translate.is_empty() || !self.rotate.is_empty() || !self.scale.is_empty()
    }

    /// The whole transform: `translate`, `rotate`, `scale`, then `transform`, as CSS composes them.
    pub fn full_transform(&self) -> std::borrow::Cow<'_, [TransformOp]> {
        if self.translate.is_empty() && self.rotate.is_empty() && self.scale.is_empty() {
            return std::borrow::Cow::Borrowed(&self.transform);
        }
        let mut v = Vec::with_capacity(self.translate.len() + self.rotate.len() + self.scale.len() + self.transform.len());
        v.extend_from_slice(&self.translate);
        v.extend_from_slice(&self.rotate);
        v.extend_from_slice(&self.scale);
        v.extend_from_slice(&self.transform);
        std::borrow::Cow::Owned(v)
    }

    /// True when `other` would lay out identically: every property that feeds
    /// box generation, Taffy styles or text measurement is equal. Paint-only
    /// properties (colours, shadows, transforms, opacity, filters, …) are ignored,
    /// so a change confined to those can repaint without re-laying-out.
    pub fn layout_eq(&self, other: &Self) -> bool {
        self.display == other.display
            && self.position == other.position
            && self.inset == other.inset
            && self.anchor_exprs == other.anchor_exprs
            && self.anchor_name == other.anchor_name
            && self.position_anchor == other.position_anchor
            && self.position_area == other.position_area
            && self.position_try == other.position_try
            && self.float == other.float
            && self.shape_outside == other.shape_outside
            && self.shape_image == other.shape_image
            && self.shape_image_threshold == other.shape_image_threshold
            && self.clear == other.clear
            && self.overflow_x == other.overflow_x
            && self.overflow_y == other.overflow_y
            && self.box_sizing == other.box_sizing
            && self.width == other.width
            && self.height == other.height
            && self.min_width == other.min_width
            && self.min_height == other.min_height
            && self.max_width == other.max_width
            && self.max_height == other.max_height
            && self.aspect_ratio == other.aspect_ratio
            && self.margin == other.margin
            && self.padding == other.padding
            && self.border_width == other.border_width
            && self.flex_direction == other.flex_direction
            && self.flex_wrap == other.flex_wrap
            && self.flex_grow.to_bits() == other.flex_grow.to_bits()
            && self.flex_shrink.to_bits() == other.flex_shrink.to_bits()
            && self.flex_basis == other.flex_basis
            && self.order == other.order
            && self.align_items == other.align_items
            && self.align_self == other.align_self
            && self.align_content == other.align_content
            && self.justify_content == other.justify_content
            && self.justify_items == other.justify_items
            && self.justify_self == other.justify_self
            && self.row_gap == other.row_gap
            && self.column_gap == other.column_gap
            && self.column_count == other.column_count
            && self.column_width == other.column_width
            && self.column_span_all == other.column_span_all
            && self.table_layout == other.table_layout
            && self.grid_template_columns == other.grid_template_columns
            && self.grid_template_rows == other.grid_template_rows
            && self.grid_template_areas == other.grid_template_areas
            && self.grid_auto_columns == other.grid_auto_columns
            && self.grid_auto_rows == other.grid_auto_rows
            && self.grid_auto_flow == other.grid_auto_flow
            && self.grid_column == other.grid_column
            && self.grid_row == other.grid_row
            && self.grid_area == other.grid_area
            && self.content == other.content
            && self.font_family == other.font_family
            && self.font_size.to_bits() == other.font_size.to_bits()
            && self.font_weight == other.font_weight
            && self.font_style == other.font_style
            && self.line_height == other.line_height
            && self.letter_spacing.to_bits() == other.letter_spacing.to_bits()
            && self.word_spacing.to_bits() == other.word_spacing.to_bits()
            && self.text_align == other.text_align
            && self.text_transform == other.text_transform
            && self.white_space == other.white_space
            && self.word_break == other.word_break
            && self.text_wrap_style == other.text_wrap_style
            && self.border_collapse == other.border_collapse
            && self.border_spacing == other.border_spacing
            && self.line_clamp == other.line_clamp
            && self.container_type == other.container_type
            && self.text_overflow_ellipsis == other.text_overflow_ellipsis
            && self.list_style_none == other.list_style_none
            && self.list_style_type == other.list_style_type
            && self.text_indent == other.text_indent
            && self.list_style_position == other.list_style_position
            // `visibility` preserves space, so it never affects layout.
            // Everything else (colours, backgrounds, shadows, transforms, opacity,
            // filters, clip-path, outlines, cursors, …) is paint-only.
    }

    /// True when an animatable/transitionable property can change box geometry.
    /// Paint-only props (opacity, colours, shadows, transforms, …) return false,
    /// so their animations repaint without a Taffy re-solve.
    pub fn is_layout_prop(prop: &str) -> bool {
        matches!(
            prop,
            "width"
                | "height"
                | "min-width"
                | "min-height"
                | "max-width"
                | "max-height"
                | "margin"
                | "margin-top"
                | "margin-right"
                | "margin-bottom"
                | "margin-left"
                | "padding"
                | "padding-top"
                | "padding-right"
                | "padding-bottom"
                | "padding-left"
                | "top"
                | "right"
                | "bottom"
                | "left"
                | "font-size"
                | "letter-spacing"
                | "word-spacing"
                | "flex-grow"
                | "flex-shrink"
                | "flex-basis"
                | "flex"
                | "gap"
                | "row-gap"
                | "column-gap"
                | "border-width"
                | "border-top-width"
                | "border-right-width"
                | "border-bottom-width"
                | "border-left-width"
                | "border"
                | "all"
        )
    }

    /// True when a keyframe/animation declaration name can affect layout.
    /// Paint-only names (colours, opacity, shadows, transforms, …) return false;
    /// unknown names return true (conservative: assume a re-layout is needed).
    pub fn decl_affects_layout(name: &str) -> bool {
        let n = name.trim().to_ascii_lowercase();
        if n.starts_with("--") {
            return true;
        }
        match n.as_str() {
            "opacity" | "color" | "background-color" | "background" | "border-color" | "border-radius"
            | "offset-distance" | "offset-path" | "offset-rotate" | "outline-color" | "transform" | "translate" | "rotate" | "scale" | "box-shadow" | "text-shadow" | "filter"
            | "backdrop-filter" | "clip-path" | "mask-image" | "mask" | "visibility"
            | "z-index" | "pointer-events" | "cursor" | "object-fit" => false,
            _ => true,
        }
    }

    /// Number of multi-column tracks, if this box establishes a column container.
    /// `column-count` wins; otherwise `column-width` derives a count against `basis`
    /// (the containing-block width estimate) and `column-gap`.
    pub fn multicol_count(&self, basis: f32) -> Option<u16> {
        if let Some(n) = self.column_count {
            return (n > 1).then_some(n);
        }
        let w = match self.column_width {
            Dim::Px(w) if w > 0.0 => w,
            _ => return None,
        };
        let gap = match self.column_gap {
            Dim::Px(g) => g.max(0.0),
            _ => 0.0,
        };
        let n = ((basis + gap) / (w + gap)).floor() as u16;
        (n > 1).then_some(n.min(16))
    }

    pub fn is_table(&self) -> bool {
        matches!(self.display, Display::Table | Display::InlineTable)
    }

    /// Internal table rows/groups dissolve so their cells become direct grid items.
    pub fn is_table_row_or_group(&self) -> bool {
        matches!(
            self.display,
            Display::TableRow | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup
        )
    }

    pub fn is_scroll_container(&self) -> bool {
        matches!(self.overflow_x, Overflow::Scroll | Overflow::Auto | Overflow::Hidden | Overflow::Clip)
            || matches!(self.overflow_y, Overflow::Scroll | Overflow::Auto | Overflow::Hidden | Overflow::Clip)
    }

    pub fn clips_overflow(&self) -> bool {
        !matches!(self.overflow_x, Overflow::Visible) || !matches!(self.overflow_y, Overflow::Visible)
    }

    /// True when this box establishes a stacking context.
    pub fn creates_stacking_context(&self) -> bool {
        self.opacity < 1.0
            || self.has_transform()
            || (self.position != Position::Static && self.z_index.is_some())
            || matches!(self.position, Position::Fixed | Position::Sticky)
            // Filter, backdrop-filter, clip-path and mask effects isolate their subtree,
            // so they establish a stacking context like opacity does.
            || !self.filter.is_empty()
            || !self.backdrop_filter.is_empty()
            || !matches!(self.clip_path, ClipPath::None)
            || (self.mask_image.is_some() || self.mask_gradient.is_some())
            || self.perspective.is_some()
            || self.transform_style == TransformStyle::Preserve3d
    }
}

/// Cache cumulative arc lengths once per parsed SVG path, shared by animation samples.
#[derive(Clone, Debug, PartialEq)]
pub enum MotionPath {
    Path(SvgMotionPath),
    Ray { angle: f32, size: RaySize, contain: bool, at: (Dim, Dim) },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RaySize { ClosestSide, FarthestSide, ClosestCorner, FarthestCorner, Sides }

#[derive(Clone, Debug, PartialEq)]
pub struct SvgMotionPath {
    segments: Vec<(f64, kurbo::PathSeg)>,
    closed: bool,
}

impl SvgMotionPath {
    pub(crate) fn parse(data: &str) -> Option<Self> {
        use kurbo::ParamCurveArclen;
        let path = kurbo::BezPath::from_svg(data).ok()?;
        if !path.is_finite() { return None; }
        let mut segments = Vec::new();
        let mut total = 0.0;
        for seg in path.segments() {
            let length = seg.arclen(0.01);
            if length > 0.0 {
                total += length;
                segments.push((total, seg));
            }
        }
        let closed = matches!(path.elements().last(), Some(kurbo::PathEl::ClosePath));
        (!segments.is_empty() && total.is_finite()).then_some(Self { segments, closed })
    }

    pub fn sample(&self, distance: Dim) -> (f32, f32, f32) {
        use kurbo::{ParamCurve, ParamCurveArclen};
        let total = self.segments.last().unwrap().0;
        let d = distance.resolve(total as f32).unwrap_or_default() as f64;
        let d = if self.closed { d.rem_euclid(total) } else { d.clamp(0.0, total) };
        let i = self.segments.partition_point(|(end, _)| *end <= d).min(self.segments.len() - 1);
        let start = if i == 0 { 0.0 } else { self.segments[i - 1].0 };
        let seg = self.segments[i].1;
        let t = seg.inv_arclen(d - start, 0.01);
        let point = seg.eval(t);
        let tangent = seg.eval((t + 1e-5).min(1.0)) - seg.eval((t - 1e-5).max(0.0));
        (point.x as f32, point.y as f32, tangent.atan2() as f32)
    }
}

impl MotionPath {
    pub fn sample_in(&self, distance: Dim, (w, h): (f32, f32), element: (f32, f32)) -> (f32, f32, f32) {
        let (angle, size, contain, at) = match self {
            Self::Path(path) => return path.sample(distance),
            Self::Ray { angle, size, contain, at } => (*angle, *size, *contain, *at),
        };
        let x = at.0.resolve(w).unwrap_or(w * 0.5);
        let y = at.1.resolve(h).unwrap_or(h * 0.5);
        let (nx, ny) = (x.abs().min((w - x).abs()), y.abs().min((h - y).abs()));
        let (fx, fy) = (x.abs().max((w - x).abs()), y.abs().max((h - y).abs()));
        // CSS angles start at twelve o'clock and increase clockwise.
        let tangent = angle - std::f32::consts::FRAC_PI_2;
        let (dy, dx) = tangent.sin_cos();
        let mut length = match size {
            RaySize::ClosestSide => nx.min(ny),
            RaySize::FarthestSide => fx.max(fy),
            RaySize::ClosestCorner => nx.hypot(ny),
            RaySize::FarthestCorner => fx.hypot(fy),
            RaySize::Sides if x <= 0.0 || x >= w || y <= 0.0 || y >= h => 0.0,
            RaySize::Sides => {
                let edge = |p: f32, span: f32, dir: f32| {
                    if dir > 0.0 { (span - p) / dir } else if dir < 0.0 { -p / dir } else { f32::INFINITY }
                };
                edge(x, w, dx).min(edge(y, h, dy))
            }
        };
        if contain {
            length = (length - element.0.max(element.1) * 0.5).max(0.0);
        }
        let d = distance.resolve(length).unwrap_or_default();
        (x + dx * d, y + dy * d, tangent)
    }
}
