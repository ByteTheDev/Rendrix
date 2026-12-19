//! Property parsing and application: turns `name: value` into fields of [`ComputedStyle`].
//! Shorthands are expanded here; this is table-driven by property name, not by element type.

use crate::color::Color;
use crate::style::*;
use crate::values::*;

#[derive(Debug, Clone)]
pub struct StyleContext {
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub root_font_size: f32,
    /// `env(safe-area-inset-top/right/bottom/left)` in CSS px (notches, rounded corners, system bars).
    pub safe_area: [f32; 4],
    /// `env(keyboard-inset-height)` in CSS px: the on-screen keyboard overlapping the viewport.
    pub keyboard_h: f32,
    /// Sizes of query containers from the last layout, keyed by element id. Populated by
    /// `rendrix-core` before restyle; empty in isolated CSS tests.
    pub container_sizes: std::sync::Arc<std::collections::HashMap<u64, ContainerInfo>>,
    /// Basis for container units of the element being computed, as (width, height). `None`
    /// means "no container", so the units fall back to the viewport.
    pub container_basis: (Option<f32>, Option<f32>),
    /// The user prefers a dark colour scheme (`prefers-color-scheme: dark`); used by
    /// `light-dark()` for elements with `color-scheme: light dark`.
    pub dark: bool,
    /// Custom property values that win over the cascade, such as animated `@property` values.
    pub custom_overrides: Option<std::sync::Arc<std::collections::BTreeMap<String, String>>>,
}

/// The query container an element sits in (or is), as measured by the last layout.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContainerInfo {
    /// Nearest container, as matched by `@container`.
    pub name: String,
    pub width: f32,
    pub height: f32,
    /// Content width of the nearest container.
    pub unit_width: Option<f32>,
    /// Content height of the nearest `container-type: size` container.
    pub unit_height: Option<f32>,
}

impl Default for StyleContext {
    fn default() -> Self {
        StyleContext {
            viewport_w: 800.0,
            viewport_h: 600.0,
            root_font_size: 16.0,
            safe_area: [0.0; 4],
            keyboard_h: 0.0,
            container_sizes: std::sync::Arc::new(std::collections::HashMap::new()),
            container_basis: (None, None),
            dark: false,
            custom_overrides: None,
        }
    }
}

/// Properties whose values are resolved first because other lengths (`em`) depend on them.
pub fn is_font_size_property(name: &str) -> bool {
    matches!(name, "font-size" | "font")
}

/// Properties the cascade applies before all others: later values are computed against them.
pub fn is_early_property(name: &str) -> bool {
    is_font_size_property(name) || matches!(name, "color" | "accent-color" | "writing-mode" | "direction")
}

/// `white-space` with its wrapping half replaced (`text-wrap-mode`), keeping how spaces collapse.
fn with_wrap_mode(ws: WhiteSpace, wrap: bool) -> WhiteSpace {
    match (ws, wrap) {
        (WhiteSpace::NoWrap, true) => WhiteSpace::Normal,
        (WhiteSpace::Pre, true) => WhiteSpace::PreWrap,
        (WhiteSpace::Normal | WhiteSpace::PreLine, false) => WhiteSpace::NoWrap,
        (WhiteSpace::PreWrap, false) => WhiteSpace::Pre,
        (ws, _) => ws,
    }
}

pub fn is_inherited_property(name: &str) -> bool {
    matches!(
        name,
        "color"
            | "font-family"
            | "font-size"
            | "font-weight"
            | "font-style"
            | "line-height"
            | "letter-spacing"
            | "word-spacing"
            | "text-align"
            | "writing-mode"
            | "direction"
            | "text-transform"
            | "white-space"
            | "text-wrap"
            | "text-wrap-style"
            | "text-wrap-mode"
            | "border-collapse"
            | "border-spacing"
            | "font-variation-settings"
            | "text-indent"
            | "scrollbar-color"
            | "list-style-position"
            | "-webkit-hyphens"
            | "hyphens"
            | "word-wrap"
            | "overflow-wrap"
            | "font-variant"
            | "font-kerning"
            | "font-variant-caps"
            | "font-variant-ligatures"
            | "font-variant-numeric"
            | "font-feature-settings"
            | "-webkit-text-stroke-color"
            | "-webkit-text-stroke"
            | "text-stroke"
            | "text-stroke-width"
            | "text-stroke-color"
            | "-webkit-text-stroke-width"
            | "text-underline-offset"
            | "-webkit-text-fill-color"
            | "accent-color"
            | "color-scheme"
            | "text-shadow"
            | "visibility"
            | "cursor"
            | "caret-color"
            | "pointer-events"
            | "user-select"
            | "list-style"
            | "list-style-type"
    )
}

/// Apply one declaration. Returns `false` if the property is unknown or the value is invalid
/// (the declaration is then ignored, as CSS requires).
pub fn apply_declaration(style: &mut ComputedStyle, parent: &ComputedStyle, name: &str, value: &str, sc: &StyleContext) -> bool {
    let value = value.trim();
    if let Some(sides) = logical_sides(name) {
        let lower = value.to_ascii_lowercase();
        if matches!(lower.as_str(), "inherit" | "initial" | "unset") {
            // None of these properties inherit, so `unset` is `initial`.
            let initial = ComputedStyle::default();
            let src = if lower == "inherit" { parent } else { &initial };
            for side in sides {
                let i = ["top", "right", "bottom", "left"].iter().position(|n| side.ends_with(n)).unwrap_or(0);
                if side.starts_with("margin") {
                    style.margin[i] = src.margin[i];
                } else if side.starts_with("padding") {
                    style.padding[i] = src.padding[i];
                } else {
                    style.inset[i] = src.inset[i];
                }
            }
            return true;
        }
    }
    if let Some(sides) = logical_border(name) {
        let lower = value.to_ascii_lowercase();
        if matches!(lower.as_str(), "inherit" | "initial" | "unset") {
            let initial = ComputedStyle::default();
            let src = if lower == "inherit" { parent } else { &initial };
            return sides.iter().all(|side| copy_property(style, src, side));
        }
    }
    match value.to_ascii_lowercase().as_str() {
        "inherit" => return copy_property(style, parent, name),
        "initial" => return copy_property(style, &ComputedStyle::default(), name),
        "unset" => {
            return if is_inherited_property(name) {
                copy_property(style, parent, name)
            } else {
                copy_property(style, &ComputedStyle::default(), name)
            }
        }
        _ => {}
    }
    // Lengths on font-size resolve against the parent's font size; everything else against our own.
    let own_fs = style.font_size;
    let mut lcx_own = LengthContext::new(own_fs, sc.root_font_size, sc.viewport_w, sc.viewport_h);
    lcx_own.container_w = sc.container_basis.0.unwrap_or(sc.viewport_w);
    lcx_own.container_h = sc.container_basis.1.unwrap_or(sc.viewport_h);
    lcx_own.vertical = style.writing_mode.is_vertical();
    let lcx_parent = LengthContext { font_size: parent.font_size, ..lcx_own };
    // Insets and sizes that use `anchor()`/`anchor-size()` are kept as text and resolved after
    // layout, once the anchors have boxes. Any other value for the slot clears it.
    if let Some(targets) = anchor_targets(name, value) {
        let uses_anchor = |v: &str| {
            let l = v.to_ascii_lowercase();
            l.contains("anchor(") || l.contains("anchor-size(")
        };
        if targets.iter().any(|(_, v)| uses_anchor(v)) {
            let mut trial = style.clone();
            for (side, v) in &targets {
                let slot = anchor_slot(side).unwrap_or(0);
                trial.anchor_exprs.retain(|(s, _)| *s != slot);
                if uses_anchor(v) {
                    trial.anchor_exprs.push((slot, v.clone()));
                    match slot {
                        4 => trial.width = Dim::Auto,
                        5 => trial.height = Dim::Auto,
                        i => trial.inset[i as usize] = Dim::Auto,
                    }
                } else if apply_inner(&mut trial, parent, side, v, &lcx_own, &lcx_parent).is_none() {
                    return false;
                }
            }
            *style = trial;
            return true;
        }
        if !style.anchor_exprs.is_empty() {
            for (side, _) in &targets {
                let slot = anchor_slot(side).unwrap_or(0);
                style.anchor_exprs.retain(|(s, _)| *s != slot);
            }
        }
    }
    if let Some(sides) = logical_border(name) {
        // A two-sided shorthand (`border-inline: 1px solid red`) sets both sides; a two-sided
        // longhand takes start then end (`border-inline-width: 1px 4px`).
        let shorthand = !(name.ends_with("-width") || name.ends_with("-color") || name.ends_with("-style"));
        let parts = if shorthand { vec![value.to_string()] } else { split_ws(value) };
        let vals: Vec<&str> = match (sides.len(), parts.len()) {
            (1, _) => vec![value],
            (2, 1) => vec![parts[0].as_str(), parts[0].as_str()],
            (2, 2) => vec![parts[0].as_str(), parts[1].as_str()],
            _ => return false,
        };
        let mut trial = style.clone();
        for (side, v) in sides.iter().zip(vals) {
            if apply_inner(&mut trial, parent, side, v, &lcx_own, &lcx_parent).is_none() {
                return false;
            }
        }
        *style = trial;
        return true;
    }
    if let Some(sides) = logical_sides(name) {
        // `margin-inline: 8px 16px` → margin-left / margin-right, and so on. One value sets both
        // sides; two set start then end. Parse every part first so a bad value changes nothing.
        let parts = split_ws(value);
        let vals: Vec<&str> = match (sides.len(), parts.len()) {
            (1, 1) => vec![parts[0].as_str()],
            (2, 1) => vec![parts[0].as_str(), parts[0].as_str()],
            (2, 2) => vec![parts[0].as_str(), parts[1].as_str()],
            _ => return false,
        };
        let mut trial = style.clone();
        for (side, v) in sides.iter().zip(vals) {
            if apply_inner(&mut trial, parent, side, v, &lcx_own, &lcx_parent).is_none() {
                return false;
            }
        }
        *style = trial;
        return true;
    }
    apply_inner(style, parent, name, value, &lcx_own, &lcx_parent).is_some()
}

/// Physical longhands for a logical margin/padding/inset property in the engine's
/// horizontal-tb, left-to-right flow: `*-inline` is left/right and `*-block` is top/bottom.
fn anchor_slot(name: &str) -> Option<u8> {
    Some(match name {
        "top" => 0,
        "right" => 1,
        "bottom" => 2,
        "left" => 3,
        "width" => 4,
        "height" => 5,
        _ => return None,
    })
}

/// The physical inset/size longhands a declaration sets, each with its value, when they are
/// slots `anchor()`/`anchor-size()` can fill.
fn anchor_targets(name: &str, value: &str) -> Option<Vec<(String, String)>> {
    let name = name.to_ascii_lowercase();
    if anchor_slot(&name).is_some() {
        return Some(vec![(name, value.to_string())]);
    }
    if name == "inset" {
        let p = split_ws(value);
        let (t, r, b, l) = match p.len() {
            1 => (0, 0, 0, 0),
            2 => (0, 1, 0, 1),
            3 => (0, 1, 2, 1),
            4 => (0, 1, 2, 3),
            _ => return None,
        };
        return Some(vec![("top".into(), p[t].clone()), ("right".into(), p[r].clone()), ("bottom".into(), p[b].clone()), ("left".into(), p[l].clone())]);
    }
    if name.starts_with("inset-") {
        let sides = logical_sides(&name)?;
        let p = split_ws(value);
        return Some(sides.iter().enumerate().map(|(i, s)| (s.to_string(), p.get(i).or(p.first()).cloned().unwrap_or_default())).collect());
    }
    if name == "inline-size" || name == "block-size" {
        return Some(vec![(if name == "inline-size" { "width" } else { "height" }.to_string(), value.to_string())]);
    }
    None
}

pub fn logical_sides(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "margin-inline" => &["margin-left", "margin-right"],
        "margin-block" => &["margin-top", "margin-bottom"],
        "margin-inline-start" => &["margin-left"],
        "margin-inline-end" => &["margin-right"],
        "margin-block-start" => &["margin-top"],
        "margin-block-end" => &["margin-bottom"],
        "padding-inline" => &["padding-left", "padding-right"],
        "padding-block" => &["padding-top", "padding-bottom"],
        "padding-inline-start" => &["padding-left"],
        "padding-inline-end" => &["padding-right"],
        "padding-block-start" => &["padding-top"],
        "padding-block-end" => &["padding-bottom"],
        "inset-inline" => &["left", "right"],
        "inset-block" => &["top", "bottom"],
        "inset-inline-start" => &["left"],
        "inset-inline-end" => &["right"],
        "inset-block-start" => &["top"],
        "inset-block-end" => &["bottom"],
        _ => return None,
    })
}

/// Physical longhands for a logical border property (horizontal-tb, left-to-right): the
/// `*-inline*` sides are left/right, `*-block*` top/bottom, and `border-start-start-radius`
/// the top-left corner.
pub fn logical_border(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "border-inline" => &["border-left", "border-right"],
        "border-inline-start" => &["border-left"],
        "border-inline-end" => &["border-right"],
        "border-inline-width" => &["border-left-width", "border-right-width"],
        "border-inline-start-width" => &["border-left-width"],
        "border-inline-end-width" => &["border-right-width"],
        "border-inline-color" => &["border-left-color", "border-right-color"],
        "border-inline-start-color" => &["border-left-color"],
        "border-inline-end-color" => &["border-right-color"],
        "border-inline-style" => &["border-left-style", "border-right-style"],
        "border-inline-start-style" => &["border-left-style"],
        "border-inline-end-style" => &["border-right-style"],
        "border-block" => &["border-top", "border-bottom"],
        "border-block-start" => &["border-top"],
        "border-block-end" => &["border-bottom"],
        "border-block-width" => &["border-top-width", "border-bottom-width"],
        "border-block-start-width" => &["border-top-width"],
        "border-block-end-width" => &["border-bottom-width"],
        "border-block-color" => &["border-top-color", "border-bottom-color"],
        "border-block-start-color" => &["border-top-color"],
        "border-block-end-color" => &["border-bottom-color"],
        "border-block-style" => &["border-top-style", "border-bottom-style"],
        "border-block-start-style" => &["border-top-style"],
        "border-block-end-style" => &["border-bottom-style"],
        "border-start-start-radius" => &["border-top-left-radius"],
        "border-start-end-radius" => &["border-top-right-radius"],
        "border-end-start-radius" => &["border-bottom-left-radius"],
        "border-end-end-radius" => &["border-bottom-right-radius"],
        _ => return None,
    })
}

fn copy_property(dst: &mut ComputedStyle, src: &ComputedStyle, name: &str) -> bool {
    macro_rules! cp {
        ($($f:ident),+) => {{ $(dst.$f = src.$f.clone();)+ true }};
    }
    match name {
        "display" => cp!(display),
        "float" => cp!(float),
        "clear" => cp!(clear),
        "column-count" => cp!(column_count),
        "column-width" => cp!(column_width),
        "column-span" => cp!(column_span_all),
        "table-layout" => cp!(table_layout),
        "columns" => cp!(column_count, column_width),
        "position" => cp!(position),
        "top" => {
            dst.inset[0] = src.inset[0];
            true
        }
        "right" => {
            dst.inset[1] = src.inset[1];
            true
        }
        "bottom" => {
            dst.inset[2] = src.inset[2];
            true
        }
        "left" => {
            dst.inset[3] = src.inset[3];
            true
        }
        "z-index" => cp!(z_index),
        "overflow-x" => cp!(overflow_x),
        "overflow-y" => cp!(overflow_y),
        "overflow" => cp!(overflow_x, overflow_y),
        "box-sizing" => cp!(box_sizing),
        "visibility" => cp!(visibility),
        "opacity" => cp!(opacity),
        "pointer-events" => cp!(pointer_events),
        "cursor" => cp!(cursor),
        "user-select" => cp!(user_select),
        "touch-action" => cp!(touch_action),
        "width" => cp!(width, fit_content_limit),
        "height" => cp!(height),
        "min-width" => cp!(min_width),
        "min-height" => cp!(min_height),
        "max-width" => cp!(max_width),
        "max-height" => cp!(max_height),
        "aspect-ratio" => cp!(aspect_ratio),
        "margin" => cp!(margin),
        "padding" => cp!(padding),
        "border-width" => cp!(border_width),
        "border-style" => cp!(border_style),
        "border-color" => cp!(border_color),
        "border" => cp!(border_width, border_style, border_color),
        "border-radius" => cp!(border_radius),
        "flex-direction" => cp!(flex_direction),
        "flex-wrap" => cp!(flex_wrap),
        "flex-grow" => cp!(flex_grow),
        "flex-shrink" => cp!(flex_shrink),
        "flex-basis" => cp!(flex_basis),
        "flex" => cp!(flex_grow, flex_shrink, flex_basis),
        "order" => cp!(order),
        "align-items" => cp!(align_items),
        "align-self" => cp!(align_self),
        "align-content" => cp!(align_content),
        "justify-content" => cp!(justify_content),
        "justify-items" => cp!(justify_items),
        "justify-self" => cp!(justify_self),
        "row-gap" => cp!(row_gap),
        "column-gap" => cp!(column_gap),
        "gap" => cp!(row_gap, column_gap),
        "color" => cp!(color),
        "background-color" => cp!(background_color),
        "background-image" => cp!(background_images),
        "background-size" => cp!(background_size),
        "background-repeat" => cp!(background_repeat),
        "background-position" => cp!(background_position),
        "background" => cp!(background_color, background_images, background_size, background_repeat, background_position, background_clip, background_attachment),
        "box-shadow" => cp!(box_shadow),
        "transform" => cp!(transform),
        "transform-origin" => cp!(transform_origin),
        "object-fit" => cp!(object_fit),
        "content" => cp!(content),
        "font-family" => cp!(font_family),
        "font-size" => cp!(font_size),
        "font-weight" => cp!(font_weight),
        "font-style" => cp!(font_style),
        "line-height" => cp!(line_height),
        "letter-spacing" => cp!(letter_spacing),
        "word-spacing" => cp!(word_spacing),
        "text-align" => cp!(text_align),
        "writing-mode" => cp!(writing_mode),
        "direction" => cp!(direction),
        "inline-size" => {
            if dst.writing_mode.is_vertical() {
                dst.height = src.height;
            } else {
                dst.width = src.width;
            }
            true
        }
        "block-size" => {
            if dst.writing_mode.is_vertical() {
                dst.width = src.width;
            } else {
                dst.height = src.height;
            }
            true
        }
        "text-decoration" | "text-decoration-line" | "text-decoration-color" | "text-decoration-style" | "text-decoration-thickness" => cp!(text_decoration),
        "text-transform" => cp!(text_transform),
        "white-space" => cp!(white_space),
        "word-break" => cp!(word_break),
        "text-wrap-style" => cp!(text_wrap_style),
        "-webkit-mask-repeat" => cp!(mask_repeat),
        "mask-repeat" => cp!(mask_repeat),
        "-webkit-mask-position" => cp!(mask_position),
        "mask-position" => cp!(mask_position),
        "-webkit-mask-size" => cp!(mask_size),
        "mask-size" => cp!(mask_size),
        "font-variation-settings" => cp!(font_variations),
        "view-transition-name" => cp!(view_transition_name),
        "scroll-padding" => cp!(scroll_padding),
        "scroll-margin" => cp!(scroll_margin),
        "scroll-snap-stop" => cp!(scroll_snap_stop),
        "scroll-snap-align" => cp!(scroll_snap_align),
        "scroll-snap-type" => cp!(scroll_snap_type),
        "view-timeline-axis" => cp!(view_timeline),
        "view-timeline-name" => cp!(view_timeline),
        "view-timeline" => cp!(view_timeline),
        "scroll-timeline-axis" => cp!(scroll_timeline),
        "scroll-timeline-name" => cp!(scroll_timeline),
        "scroll-timeline" => cp!(scroll_timeline),
        "animation-range-end" => cp!(animation_range),
        "animation-range-start" => cp!(animation_range),
        "animation-range" => cp!(animation_range),
        "animation-timeline" => cp!(animation_timeline),
        "position-try" => cp!(position_try),
        "position-try-fallbacks" => cp!(position_try),
        "position-area" => cp!(position_area),
        "position-anchor" => cp!(position_anchor),
        "anchor-name" => cp!(anchor_name),
        "transform-style" => cp!(transform_style),
        "backface-visibility" => cp!(backface_visibility),
        "perspective-origin" => cp!(perspective_origin),
        "perspective" => cp!(perspective),
        "counter-set" => cp!(counter_set),
        "counter-increment" => cp!(counter_increment),
        "counter-reset" => cp!(counter_reset),
        "object-position" => cp!(object_position),
        "text-indent" => cp!(text_indent),
        "scale" => cp!(scale),
        "rotate" => cp!(rotate),
        "offset-path" => cp!(offset_path),
        "offset-distance" => cp!(offset_distance),
        "offset-rotate" => cp!(offset_rotate),
        "translate" => cp!(translate),
        "border-image-repeat" => cp!(border_image),
        "border-image-outset" => cp!(border_image),
        "border-image-width" => cp!(border_image),
        "border-image-slice" => cp!(border_image),
        "border-image-source" => cp!(border_image),
        "border-image" => cp!(border_image),
        "will-change" | "contain" | "content-visibility" | "transition-behavior" | "overscroll-behavior" | "overscroll-behavior-x" | "overscroll-behavior-y" | "scrollbar-gutter" | "print-color-adjust" | "-webkit-print-color-adjust" | "forced-color-adjust" | "-webkit-tap-highlight-color" | "-webkit-font-smoothing" | "-moz-osx-font-smoothing" | "text-rendering" | "font-smooth" | "anchor-scope" | "position-visibility" | "position-try-order" => true,
        "background-attachment" => cp!(background_attachment),
        "scrollbar-color" => cp!(scrollbar_color),
        "scrollbar-width" => cp!(scrollbar_width),
        "-webkit-appearance" => cp!(appearance),
        "appearance" => cp!(appearance),
        "scroll-behavior" => cp!(scroll_behavior),
        "list-style-position" => cp!(list_style_position),
        "-webkit-hyphens" => cp!(hyphens),
        "hyphens" => cp!(hyphens),
        "word-wrap" => cp!(overflow_wrap),
        "overflow-wrap" => cp!(overflow_wrap),
        "vertical-align" => cp!(vertical_align),
        "outline" => cp!(outline_width, outline_color, outline_style),
        "outline-width" => cp!(outline_width),
        "outline-style" => cp!(outline_style),
        "outline-color" => cp!(outline_color),
        "outline-offset" => cp!(outline_offset),
        "font-feature-settings" | "font-variant-numeric" | "font-variant-ligatures" | "font-variant-caps" | "font-kerning" | "font-variant" => cp!(font_features),
        "-webkit-text-stroke-color" => cp!(text_stroke_color),
        "-webkit-text-stroke-width" | "text-stroke-width" => cp!(text_stroke_width),
        "-webkit-text-stroke" | "text-stroke" => cp!(text_stroke_width, text_stroke_color),
        "text-stroke-color" => cp!(text_stroke_color),
        "text-underline-offset" => cp!(text_underline_offset),
        "-webkit-text-fill-color" => cp!(text_fill_color),
        "-webkit-background-clip" => cp!(background_clip),
        "background-clip" => cp!(background_clip),
        "background-blend-mode" => cp!(background_blend_mode),
        "isolation" => cp!(isolation),
        "mix-blend-mode" => cp!(mix_blend_mode),
        "resize" => cp!(resize),
        "accent-color" => cp!(accent_color),
        "color-scheme" => cp!(color_scheme),
        "text-wrap-mode" => cp!(white_space),
        "text-wrap" => cp!(text_wrap_style, white_space),
        "border-collapse" => cp!(border_collapse),
        "border-spacing" => cp!(border_spacing),
        "-webkit-line-clamp" | "line-clamp" => cp!(line_clamp),
        "container-type" => cp!(container_type),
        "container-name" => cp!(container_name),
        "container" => cp!(container_name, container_type),
        "text-overflow" => cp!(text_overflow_ellipsis),
        "text-shadow" => cp!(text_shadow),
        "filter" => cp!(filter),
        "backdrop-filter" => cp!(backdrop_filter),
        "shape-outside" => cp!(shape_outside, shape_image),
        "shape-image-threshold" => cp!(shape_image_threshold),
        "clip-path" => cp!(clip_path),
        "mask-image" | "-webkit-mask-image" | "mask" | "-webkit-mask" => cp!(mask_image, mask_gradient, mask_size, mask_position, mask_repeat),
        "caret-color" => cp!(caret_color),
        "list-style" => cp!(list_style_none, list_style_type, list_style_position),
        "list-style-type" => cp!(list_style_none, list_style_type),
        "transition" => cp!(transitions),
        "animation" => cp!(animations),
        "grid-template-columns" => cp!(grid_template_columns),
        "grid-template-rows" => cp!(grid_template_rows),
        "grid-template-areas" => cp!(grid_template_areas),
        "grid-template" => cp!(grid_template_columns, grid_template_rows, grid_template_areas),
        "grid-auto-columns" => cp!(grid_auto_columns),
        "grid-auto-rows" => cp!(grid_auto_rows),
        "grid-auto-flow" => cp!(grid_auto_flow),
        "grid-column" => cp!(grid_column),
        "grid-row" => cp!(grid_row),
        "grid-area" => cp!(grid_area, grid_column, grid_row),
        _ => false,
    }
}

fn box4<T: Copy>(vals: &[T]) -> Option<[T; 4]> {
    match vals.len() {
        1 => Some([vals[0]; 4]),
        2 => Some([vals[0], vals[1], vals[0], vals[1]]),
        3 => Some([vals[0], vals[1], vals[2], vals[1]]),
        4 => Some([vals[0], vals[1], vals[2], vals[3]]),
        _ => None,
    }
}

fn dims(value: &str, cx: &LengthContext, allow_auto: bool, allow_negative: bool) -> Option<Vec<Dim>> {
    let parts = split_ws(value);
    let mut out = Vec::new();
    for p in &parts {
        let d = parse_length(p, cx)?;
        if matches!(d, Dim::Auto) && !allow_auto {
            return None;
        }
        if !allow_negative {
            match d {
                Dim::Px(v) | Dim::Percent(v) if v < 0.0 => return None,
                _ => {}
            }
        }
        out.push(d);
    }
    Some(out)
}

fn parse_border_width(s: &str, cx: &LengthContext) -> Option<f32> {
    match s.to_ascii_lowercase().as_str() {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => parse_px(s, cx).filter(|v| *v >= 0.0),
    }
}

/// Math functions in number and angle positions only see font-relative units at their
/// defaults; `calc(1 / 3)`, `round(2.6)` and `sin(30deg)` need no context at all.
fn math_cx() -> LengthContext {
    LengthContext::new(16.0, 16.0, 0.0, 0.0)
}

fn parse_variant_numeric(v: &str) -> Option<Vec<([u8; 4], u32)>> {
    let mut out = Vec::new();
    for t in split_ws(v) {
        out.push(match t.to_ascii_lowercase().as_str() {
            "normal" => continue,
            "lining-nums" => (*b"lnum", 1),
            "oldstyle-nums" => (*b"onum", 1),
            "proportional-nums" => (*b"pnum", 1),
            "tabular-nums" => (*b"tnum", 1),
            "diagonal-fractions" => (*b"frac", 1),
            "stacked-fractions" => (*b"afrc", 1),
            "ordinal" => (*b"ordn", 1),
            "slashed-zero" => (*b"zero", 1),
            _ => return None,
        });
    }
    Some(out)
}

fn parse_variant_ligatures(v: &str) -> Option<Vec<([u8; 4], u32)>> {
    let mut out = Vec::new();
    for t in split_ws(v) {
        match t.to_ascii_lowercase().as_str() {
            "normal" => {}
            "none" => out.extend([(*b"liga", 0), (*b"clig", 0), (*b"dlig", 0), (*b"hlig", 0), (*b"calt", 0)]),
            "common-ligatures" => out.extend([(*b"liga", 1), (*b"clig", 1)]),
            "no-common-ligatures" => out.extend([(*b"liga", 0), (*b"clig", 0)]),
            "discretionary-ligatures" => out.push((*b"dlig", 1)),
            "no-discretionary-ligatures" => out.push((*b"dlig", 0)),
            "historical-ligatures" => out.push((*b"hlig", 1)),
            "no-historical-ligatures" => out.push((*b"hlig", 0)),
            "contextual" => out.push((*b"calt", 1)),
            "no-contextual" => out.push((*b"calt", 0)),
            _ => return None,
        }
    }
    Some(out)
}

fn parse_variant_caps(v: &str) -> Option<Vec<([u8; 4], u32)>> {
    Some(match v.trim().to_ascii_lowercase().as_str() {
        "normal" => Vec::new(),
        "small-caps" => vec![(*b"smcp", 1)],
        "all-small-caps" => vec![(*b"smcp", 1), (*b"c2sc", 1)],
        "petite-caps" => vec![(*b"pcap", 1)],
        "all-petite-caps" => vec![(*b"pcap", 1), (*b"c2pc", 1)],
        "unicase" => vec![(*b"unic", 1)],
        "titling-caps" => vec![(*b"titl", 1)],
        _ => return None,
    })
}

/// A `text-decoration-thickness` length or percentage (of the font size).
fn parse_decoration_thickness(v: &str, cx: &LengthContext) -> Option<Dim> {
    match parse_length(v, cx)? {
        d @ Dim::Px(p) if p >= 0.0 => Some(d),
        d @ Dim::Percent(p) if p >= 0.0 => Some(d),
        _ => None,
    }
}

fn parse_number(s: &str) -> Option<f32> {
    if let Some(v) = crate::values::math_number(s, &math_cx()) {
        return Some(v);
    }
    let (n, u) = split_number(s)?;
    if u.is_empty() {
        Some(n)
    } else {
        None
    }
}

fn parse_angle(s: &str) -> Option<f32> {
    if let Some(v) = crate::values::math_angle(s, &math_cx()) {
        return Some(v);
    }
    let (n, u) = split_number(s)?;
    match u.as_str() {
        "deg" | "" => Some(n.to_radians()),
        "rad" => Some(n),
        "grad" => Some(n * std::f32::consts::PI / 200.0),
        "turn" => Some(n * std::f32::consts::TAU),
        _ => None,
    }
}

fn apply_inner(
    st: &mut ComputedStyle,
    parent: &ComputedStyle,
    name: &str,
    v: &str,
    cx: &LengthContext,
    pcx: &LengthContext,
) -> Option<()> {
    match name {
        "display" => st.display = Display::parse(v)?,
        "float" => st.float = Float::parse(v)?,
        "clear" => st.clear = Clear::parse(v)?,
        "column-count" => {
            st.column_count = if v.eq_ignore_ascii_case("auto") {
                None
            } else {
                Some(v.parse::<u16>().ok().filter(|n| *n >= 1)?)
            };
        }
        "table-layout" => st.table_layout = TableLayout::parse(v)?,
        "column-width" => {
            st.column_width = if v.eq_ignore_ascii_case("auto") { Dim::Auto } else { non_negative(parse_length(v, cx)?)? };
        }
        "columns" => {
            // `<column-width> || <column-count>`, either order, `auto` allowed for both.
            let mut count = Dim::Auto;
            let mut width = Dim::Auto;
            let mut seen_count = false;
            let mut seen_width = false;
            for tok in split_ws(v) {
                if tok.eq_ignore_ascii_case("auto") {
                    continue;
                } else if let Ok(n) = tok.parse::<u16>() {
                    if seen_count || n < 1 {
                        return None;
                    }
                    seen_count = true;
                    count = Dim::Px(n as f32);
                } else if let Some(d) = parse_length(&tok, cx) {
                    if seen_width || matches!(d, Dim::Percent(..) | Dim::Calc(..)) {
                        return None;
                    }
                    if matches!(d, Dim::Px(px) if px < 0.0) {
                        return None;
                    }
                    seen_width = true;
                    width = d;
                } else {
                    return None;
                }
            }
            if let Dim::Px(n) = count {
                st.column_count = Some(n as u16);
            }
            if !matches!(width, Dim::Auto) {
                st.column_width = width;
            }
        }
        "column-span" => {
            st.column_span_all = match v.to_ascii_lowercase().as_str() {
                "none" => false,
                "all" => true,
                _ => return None,
            };
        },
        "position" => st.position = Position::parse(v)?,
        "top" | "right" | "bottom" | "left" => {
            let i = ["top", "right", "bottom", "left"].iter().position(|n| *n == name)?;
            st.inset[i] = parse_length(v, cx)?;
        }
        "inset" => {
            let d = dims(v, cx, true, true)?;
            st.inset = box4(&d)?;
        }
        "z-index" => {
            st.z_index = if v.eq_ignore_ascii_case("auto") { None } else { Some(v.parse::<i32>().ok().or_else(|| crate::values::math_number(v, cx).map(|n| n.round() as i32))?) };
        }
        "overflow" => {
            let parts: Vec<_> = split_ws(v).iter().map(|p| Overflow::parse(p)).collect::<Option<_>>()?;
            match parts.len() {
                1 => {
                    st.overflow_x = parts[0];
                    st.overflow_y = parts[0];
                }
                2 => {
                    st.overflow_x = parts[0];
                    st.overflow_y = parts[1];
                }
                _ => return None,
            }
        }
        "overflow-x" => st.overflow_x = Overflow::parse(v)?,
        "overflow-y" => st.overflow_y = Overflow::parse(v)?,
        "box-sizing" => st.box_sizing = BoxSizing::parse(v)?,
        "visibility" => st.visibility = Visibility::parse(v)?,
        "opacity" => {
            let n = if let Some(p) = v.strip_suffix('%') { p.trim().parse::<f32>().ok()? / 100.0 } else { parse_number(v)? };
            st.opacity = n.clamp(0.0, 1.0);
        }
        "pointer-events" => st.pointer_events = PointerEvents::parse(v)?,
        "cursor" => {
            // The first recognised keyword in the fallback list wins.
            st.cursor = split_commas(v).iter().find_map(|c| Cursor::parse(c))?;
        }
        "user-select" => st.user_select = UserSelect::parse(v)?,
        "touch-action" => st.touch_action = parse_touch_action(v)?,
        "width" => {
            // `fit-content(L)`: shrink-to-fit with `L` in place of the available width.
            if let Some(inner) = strip_func(v.trim(), "fit-content") {
                let l = non_negative(parse_length(inner, cx)?)?;
                st.width = Dim::FitContent;
                st.fit_content_limit = Some(l);
            } else {
                st.width = non_negative(parse_size(v, cx)?)?;
                st.fit_content_limit = None;
            }
        }
        "height" => st.height = if strip_func(v.trim(), "fit-content").is_some() { Dim::FitContent } else { non_negative(parse_size(v, cx)?)? },
        "min-width" => st.min_width = non_negative(parse_length(v, cx)?)?,
        "min-height" => st.min_height = non_negative(parse_length(v, cx)?)?,
        "max-width" => st.max_width = if v.eq_ignore_ascii_case("none") { Dim::Auto } else { non_negative(parse_length(v, cx)?)? },
        "max-height" => st.max_height = if v.eq_ignore_ascii_case("none") { Dim::Auto } else { non_negative(parse_length(v, cx)?)? },
        "aspect-ratio" => {
            st.aspect_ratio = if v.eq_ignore_ascii_case("auto") {
                None
            } else if let Some((a, b)) = v.split_once('/') {
                let (a, b) = (parse_number(a.trim())?, parse_number(b.trim())?);
                if b == 0.0 {
                    return None;
                }
                Some(a / b)
            } else {
                Some(parse_number(v)?)
            };
        }
        "margin" => st.margin = box4(&dims(v, cx, true, true)?)?,
        "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            let i = ["top", "right", "bottom", "left"].iter().position(|n| name.ends_with(n))?;
            st.margin[i] = parse_length(v, cx)?;
        }
        "padding" => st.padding = box4(&dims(v, cx, false, false)?)?,
        "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            let i = ["top", "right", "bottom", "left"].iter().position(|n| name.ends_with(n))?;
            st.padding[i] = non_negative(parse_length(v, cx)?).filter(|d| !matches!(d, Dim::Auto))?;
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let sides: Vec<usize> = match name {
                "border" => vec![0, 1, 2, 3],
                "border-top" => vec![0],
                "border-right" => vec![1],
                "border-bottom" => vec![2],
                _ => vec![3],
            };
            let (mut w, mut s, mut c) = (None, None, None);
            for tok in split_ws(v) {
                if let Some(x) = BorderStyle::parse(&tok) {
                    s = Some(x);
                } else if let Some(x) = parse_border_width(&tok, cx) {
                    w = Some(x);
                } else if let Some(x) = Color::parse(&tok, st.color) {
                    c = Some(x);
                } else {
                    return None;
                }
            }
            // Per spec, omitted style resets to none; omitted width to medium; omitted color to currentcolor.
            let style = s.unwrap_or(BorderStyle::None);
            let width = if matches!(style, BorderStyle::None | BorderStyle::Hidden) { 0.0 } else { w.unwrap_or(3.0) };
            let color = c.unwrap_or(st.color);
            for i in sides {
                st.border_width[i] = width;
                st.border_style[i] = style;
                st.border_color[i] = color;
            }
        }
        "border-width" => {
            let parts: Vec<f32> = split_ws(v).iter().map(|p| parse_border_width(p, cx)).collect::<Option<_>>()?;
            let w = box4(&parts)?;
            st.border_width = w;
        }
        "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
            let i = side_index(name)?;
            st.border_width[i] = parse_border_width(v, cx)?;
        }
        "border-style" => {
            let parts: Vec<BorderStyle> = split_ws(v).iter().map(|p| BorderStyle::parse(p)).collect::<Option<_>>()?;
            st.border_style = box4(&parts)?;
        }
        "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
            st.border_style[side_index(name)?] = BorderStyle::parse(v)?;
        }
        "border-color" => {
            let cur = st.color;
            let parts: Vec<Color> = split_ws(v).iter().map(|p| Color::parse(p, cur)).collect::<Option<_>>()?;
            st.border_color = box4(&parts)?;
        }
        "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
            st.border_color[side_index(name)?] = Color::parse(v, st.color)?;
        }
        "border-radius" => {
            let first = v.split('/').next()?;
            let d = dims(first, cx, false, false)?;
            // Corner order for a 4-value list: TL TR BR BL; box4 maps 2/3-value forms correctly.
            st.border_radius = box4(&d)?;
        }
        "border-top-left-radius" | "border-top-right-radius" | "border-bottom-right-radius" | "border-bottom-left-radius" => {
            let i = match name {
                "border-top-left-radius" => 0,
                "border-top-right-radius" => 1,
                "border-bottom-right-radius" => 2,
                _ => 3,
            };
            st.border_radius[i] = non_negative(parse_length(split_ws(v).first()?, cx)?)?;
        }
        "outline" => {
            let (mut w, mut c) = (None, None);
            let mut style = BorderStyle::None;
            for tok in split_ws(v) {
                if let Some(s) = BorderStyle::parse(&tok) {
                    style = s;
                } else if let Some(x) = parse_border_width(&tok, cx) {
                    w = Some(x);
                } else if let Some(x) = Color::parse(&tok, st.color) {
                    c = Some(x);
                } else {
                    return None;
                }
            }
            // Like browsers, `outline: 2px red` (no style) draws nothing.
            st.outline_style = style;
            st.outline_width = if matches!(style, BorderStyle::None | BorderStyle::Hidden) { 0.0 } else { w.unwrap_or(3.0) };
            st.outline_color = c.unwrap_or(st.color);
        }
        "outline-width" => st.outline_width = parse_border_width(v, cx)?,
        "outline-style" => st.outline_style = BorderStyle::parse(v).filter(|s| *s != BorderStyle::Hidden)?,
        "outline-color" => st.outline_color = Color::parse(v, st.color)?,
        "outline-offset" => st.outline_offset = parse_px(v, cx)?,

        // ----- flex / alignment -----
        "flex-direction" => st.flex_direction = FlexDirection::parse(v)?,
        "flex-wrap" => st.flex_wrap = FlexWrap::parse(v)?,
        "flex-flow" => {
            for tok in split_ws(v) {
                if let Some(d) = FlexDirection::parse(&tok) {
                    st.flex_direction = d;
                } else if let Some(w) = FlexWrap::parse(&tok) {
                    st.flex_wrap = w;
                } else {
                    return None;
                }
            }
        }
        "flex-grow" => st.flex_grow = parse_number(v).filter(|n| *n >= 0.0)?,
        "flex-shrink" => st.flex_shrink = parse_number(v).filter(|n| *n >= 0.0)?,
        "flex-basis" => st.flex_basis = if v.eq_ignore_ascii_case("content") { Dim::Auto } else { parse_length(v, cx)? },
        "flex" => {
            let lower = v.to_ascii_lowercase();
            match lower.as_str() {
                "none" => {
                    st.flex_grow = 0.0;
                    st.flex_shrink = 0.0;
                    st.flex_basis = Dim::Auto;
                }
                "auto" => {
                    st.flex_grow = 1.0;
                    st.flex_shrink = 1.0;
                    st.flex_basis = Dim::Auto;
                }
                "initial" => {
                    st.flex_grow = 0.0;
                    st.flex_shrink = 1.0;
                    st.flex_basis = Dim::Auto;
                }
                _ => {
                    let toks = split_ws(v);
                    let mut nums = Vec::new();
                    let mut basis = None;
                    for t in &toks {
                        if let Some(n) = parse_number(t) {
                            nums.push(n);
                        } else if let Some(d) = parse_length(t, cx) {
                            basis = Some(d);
                        } else {
                            return None;
                        }
                    }
                    if nums.len() > 2 || nums.iter().any(|n| *n < 0.0) {
                        return None;
                    }
                    st.flex_grow = nums.first().copied().unwrap_or(1.0);
                    st.flex_shrink = nums.get(1).copied().unwrap_or(1.0);
                    // `flex: 1` means basis 0%, not auto.
                    st.flex_basis = basis.unwrap_or(Dim::Percent(0.0));
                }
            }
        }
        "order" => st.order = v.parse().ok()?,
        "align-items" => st.align_items = Align::parse(v)?,
        "align-self" => st.align_self = Align::parse(v)?,
        "align-content" => st.align_content = Align::parse(v)?,
        "justify-content" => st.justify_content = Align::parse(v)?,
        "justify-items" => st.justify_items = Align::parse(v)?,
        "justify-self" => st.justify_self = Align::parse(v)?,
        "place-items" => {
            let p = split_ws(v);
            st.align_items = Align::parse(p.first()?)?;
            st.justify_items = Align::parse(p.get(1).unwrap_or(&p[0]))?;
        }
        "place-content" => {
            let p = split_ws(v);
            st.align_content = Align::parse(p.first()?)?;
            st.justify_content = Align::parse(p.get(1).unwrap_or(&p[0]))?;
        }
        "place-self" => {
            let p = split_ws(v);
            st.align_self = Align::parse(p.first()?)?;
            st.justify_self = Align::parse(p.get(1).unwrap_or(&p[0]))?;
        }
        "gap" | "grid-gap" => {
            let d = dims(v, cx, false, false)?;
            match d.len() {
                1 => {
                    st.row_gap = d[0];
                    st.column_gap = d[0];
                }
                2 => {
                    st.row_gap = d[0];
                    st.column_gap = d[1];
                }
                _ => return None,
            }
        }
        "row-gap" | "grid-row-gap" => st.row_gap = non_negative(parse_length(v, cx)?)?,
        "column-gap" | "grid-column-gap" => st.column_gap = non_negative(parse_length(v, cx)?)?,

        // ----- grid -----
        "grid-template-columns" => st.grid_template_columns = parse_track_list(v, cx)?,
        "grid-template-rows" => st.grid_template_rows = parse_track_list(v, cx)?,
        "grid-template-areas" => st.grid_template_areas = parse_grid_template_areas(v)?,
        "grid-template" => {
            let (rows, cols) = v.split_once('/')?;
            st.grid_template_rows = parse_track_list(rows, cx)?;
            st.grid_template_columns = parse_track_list(cols, cx)?;
            st.grid_template_areas = Vec::new();
        }
        "grid-auto-columns" => st.grid_auto_columns = split_ws(v).iter().map(|t| parse_track(t, cx)).collect::<Option<_>>()?,
        "grid-auto-rows" => st.grid_auto_rows = split_ws(v).iter().map(|t| parse_track(t, cx)).collect::<Option<_>>()?,
        "grid-auto-flow" => st.grid_auto_flow = GridAutoFlow::parse(v)?,
        "grid-column" => {
            st.grid_column = parse_grid_placement(v)?;
            st.grid_area = None;
        }
        "grid-row" => {
            st.grid_row = parse_grid_placement(v)?;
            st.grid_area = None;
        }
        "grid-column-start" => {
            st.grid_column.0 = parse_grid_line(v)?;
            st.grid_area = None;
        }
        "grid-column-end" => {
            st.grid_column.1 = parse_grid_line(v)?;
            st.grid_area = None;
        }
        "grid-row-start" => {
            st.grid_row.0 = parse_grid_line(v)?;
            st.grid_area = None;
        }
        "grid-row-end" => {
            st.grid_row.1 = parse_grid_line(v)?;
            st.grid_area = None;
        }
        "grid-area" => parse_grid_area(v, st)?,

        // ----- paint -----
        "color" => st.color = Color::parse(v, parent.color)?,
        "caret-color" => st.caret_color = if v.eq_ignore_ascii_case("auto") { None } else { Some(Color::parse(v, st.color)?) },
        "background-color" => st.background_color = Color::parse(v, st.color)?,
        "background-image" => st.background_images = parse_background_images(v, st.color, cx)?,
        "background-size" => st.background_size = split_commas(v).iter().map(|l| parse_bg_size(l, cx)).collect::<Option<_>>()?,
        "background-repeat" => st.background_repeat = split_commas(v).iter().map(|l| parse_bg_repeat(l)).collect::<Option<_>>()?,
        "background-position" => st.background_position = split_commas(v).iter().map(|l| parse_bg_position(&split_ws(l), cx)).collect::<Option<_>>()?,
        "background-position-x" => {
            let xs: Vec<Dim> = split_commas(v).iter().map(|l| parse_bg_position(&split_ws(l), cx).map(|p| p.0)).collect::<Option<_>>()?;
            let ys: Vec<Dim> = st.background_position.iter().map(|p| p.1).collect();
            st.background_position = xs.iter().enumerate().map(|(i, x)| (*x, ys.get(i % ys.len().max(1)).copied().unwrap_or(Dim::Percent(0.0)))).collect();
        }
        "background-position-y" => {
            let ys: Vec<Dim> = split_commas(v).iter().map(|l| parse_bg_position(&[String::from("left"), l.clone()], cx).map(|p| p.1)).collect::<Option<_>>()?;
            let xs: Vec<Dim> = st.background_position.iter().map(|p| p.0).collect();
            st.background_position = ys.iter().enumerate().map(|(i, y)| (xs.get(i % xs.len().max(1)).copied().unwrap_or(Dim::Percent(0.0)), *y)).collect();
        }
        "background" => {
            let layers = split_commas(v);
            let mut images = Vec::new();
            let mut color = Color::TRANSPARENT;
            let mut sizes = Vec::new();
            let mut repeats = Vec::new();
            let mut positions = Vec::new();
            let mut clips = Vec::new();
            let mut attachments = Vec::new();
            for (li, layer) in layers.iter().enumerate() {
                // One box keyword sets origin and clip; with two the second is the clip.
                let mut clip = BackgroundClip::BorderBox;
                let mut attach = BackgroundAttachment::Scroll;
                // `pos / size` may be written without spaces (`0 0/16px 16px`).
                let mut spaced = String::new();
                let mut depth = 0i32;
                for c in layer.chars() {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    if c == '/' && depth == 0 {
                        spaced.push_str(" / ");
                    } else {
                        spaced.push(c);
                    }
                }
                let toks = split_ws(&spaced);
                let mut image = None;
                let mut size = BackgroundSize::Auto;
                let mut repeat_toks: Vec<String> = Vec::new();
                let mut pos_toks: Vec<String> = Vec::new();
                let mut i = 0;
                while i < toks.len() {
                    let tok = &toks[i];
                    let lower = tok.to_ascii_lowercase();
                    if tok == "/" {
                        // Size: one or two values (or cover/contain) right after the slash.
                        let mut size_toks = Vec::new();
                        while i + 1 < toks.len() && size_toks.len() < 2 {
                            let nt = toks[i + 1].to_ascii_lowercase();
                            if nt == "cover" || nt == "contain" || nt == "auto" || parse_length(&toks[i + 1], cx).is_some() {
                                size_toks.push(toks[i + 1].clone());
                                i += 1;
                                if nt == "cover" || nt == "contain" {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                        if size_toks.is_empty() {
                            return None;
                        }
                        size = parse_bg_size(&size_toks.join(" "), cx)?;
                    } else if lower == "none" {
                    } else if let Some(img) = parse_background_image(tok, st.color, cx) {
                        image = Some(img);
                    } else if matches!(lower.as_str(), "repeat" | "no-repeat" | "repeat-x" | "repeat-y" | "space" | "round") {
                        repeat_toks.push(lower);
                    } else if matches!(lower.as_str(), "center" | "top" | "bottom" | "left" | "right") || parse_length(tok, cx).is_some() {
                        pos_toks.push(tok.clone());
                    } else if let Some(c) = BackgroundClip::parse(&lower) {
                        clip = c;
                    } else if let Some(a) = BackgroundAttachment::parse(&lower) {
                        attach = a;
                    } else if let Some(c) = Color::parse(tok, st.color) {
                        if li == layers.len() - 1 {
                            color = c;
                        } else {
                            return None;
                        }
                    } else {
                        return None;
                    }
                    i += 1;
                }
                clips.push(clip);
                if let Some(img) = image {
                    images.push(img);
                    attachments.push(attach);
                    sizes.push(size);
                    repeats.push(if repeat_toks.is_empty() { BackgroundRepeat::Repeat } else { parse_bg_repeat(&repeat_toks.join(" "))? });
                    positions.push(if pos_toks.is_empty() { (Dim::Percent(0.0), Dim::Percent(0.0)) } else { parse_bg_position(&pos_toks, cx)? });
                }
            }
            st.background_color = color;
            st.background_images = images;
            st.background_attachment = if attachments.iter().all(|a| *a == BackgroundAttachment::Scroll) { Vec::new() } else { attachments };
            st.background_clip = if clips.iter().all(|c| *c == BackgroundClip::BorderBox) { Vec::new() } else { clips };
            st.background_size = if sizes.is_empty() { vec![BackgroundSize::Auto] } else { sizes };
            st.background_repeat = if repeats.is_empty() { vec![BackgroundRepeat::Repeat] } else { repeats };
            st.background_position = if positions.is_empty() { vec![(Dim::Percent(0.0), Dim::Percent(0.0))] } else { positions };
        }
        "box-shadow" => st.box_shadow = parse_shadows(v, st.color, cx)?,
        "transform" => st.transform = parse_transform(v, cx)?,
        "offset-path" => {
            st.offset_path = if v.eq_ignore_ascii_case("none") {
                None
            } else if let Some(inner) = v.strip_prefix("ray(").and_then(|s| s.strip_suffix(')')) {
                let parts = split_ws(inner);
                let mut angle = None;
                let mut size = None;
                let mut contain = false;
                let mut at = (Dim::Percent(50.0), Dim::Percent(50.0));
                for (i, token) in parts.iter().enumerate() {
                    let keyword = token.to_ascii_lowercase();
                    if keyword == "at" {
                        at = parse_bg_position(&parts[i + 1..], cx)?;
                        break;
                    }
                    if keyword == "contain" && !contain {
                        contain = true;
                        continue;
                    }
                    if let Some(a) = parse_angle(token) {
                        if angle.replace(a).is_some() { return None; }
                        continue;
                    }
                    if size.is_some() { return None; }
                    size = Some(match keyword.as_str() {
                        "closest-side" => RaySize::ClosestSide,
                        "farthest-side" => RaySize::FarthestSide,
                        "closest-corner" => RaySize::ClosestCorner,
                        "farthest-corner" => RaySize::FarthestCorner,
                        "sides" => RaySize::Sides,
                        _ => return None,
                    });
                }
                Some(std::sync::Arc::new(MotionPath::Ray {
                    angle: angle?, size: size.unwrap_or(RaySize::ClosestSide), contain, at,
                }))
            } else {
                let arg = v.strip_prefix("path(")?.strip_suffix(')')?.trim();
                let quote = arg.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                let data = arg.strip_prefix(quote)?.strip_suffix(quote)?;
                Some(std::sync::Arc::new(MotionPath::Path(SvgMotionPath::parse(data)?)))
            };
        }
        "offset-distance" => st.offset_distance = parse_length(v, cx).filter(|d| d.is_definite())?,
        "offset-rotate" => {
            let mut follow = None;
            let mut angle = None;
            for part in split_ws(v) {
                match part.to_ascii_lowercase().as_str() {
                    "auto" if follow.is_none() => follow = Some(0.0),
                    "reverse" if follow.is_none() => follow = Some(std::f32::consts::PI),
                    _ if angle.is_none() => angle = Some(parse_angle(&part)?),
                    _ => return None,
                }
            }
            if follow.is_none() && angle.is_none() { return None; }
            st.offset_rotate = (follow.is_some(), follow.unwrap_or_default() + angle.unwrap_or_default());
        }
        // Individual transforms: `translate: x [y [z]]`, `rotate: [z] <angle>`, `scale: x [y [z]]`.
        "translate" => {
            let p = split_ws(v);
            st.translate = match p.len() {
                1 if p[0].eq_ignore_ascii_case("none") => Vec::new(),
                1 => parse_transform(&format!("translate({})", p[0]), cx)?,
                2 => parse_transform(&format!("translate({}, {})", p[0], p[1]), cx)?,
                3 => parse_transform(&format!("translate3d({}, {}, {})", p[0], p[1], p[2]), cx)?,
                _ => return None,
            };
        }
        "rotate" => {
            let p = split_ws(v);
            st.rotate = match &p[..] {
                [n] if n.eq_ignore_ascii_case("none") => Vec::new(),
                [a] => parse_transform(&format!("rotate({a})"), cx)?,
                [z, a] if z.eq_ignore_ascii_case("z") => parse_transform(&format!("rotate({a})"), cx)?,
                [a, z] if z.eq_ignore_ascii_case("z") => parse_transform(&format!("rotate({a})"), cx)?,
                [k, a] | [a, k] if k.eq_ignore_ascii_case("x") || k.eq_ignore_ascii_case("y") => parse_transform(&format!("rotate{k}({a})"), cx)?,
                [x, y, z, a] => parse_transform(&format!("rotate3d({x}, {y}, {z}, {a})"), cx)?,
                _ => return None,
            };
        }
        "scale" => {
            let p: Vec<String> = split_ws(v).into_iter().map(|t| t.strip_suffix('%').and_then(|n| n.parse::<f32>().ok()).map(|n| (n / 100.0).to_string()).unwrap_or(t)).collect();
            st.scale = match p.len() {
                1 if p[0].eq_ignore_ascii_case("none") => Vec::new(),
                1 => parse_transform(&format!("scale({})", p[0]), cx)?,
                2 => parse_transform(&format!("scale({}, {})", p[0], p[1]), cx)?,
                3 => parse_transform(&format!("scale3d({}, {}, {})", p[0], p[1], p[2]), cx)?,
                _ => return None,
            };
        }
        "transform-origin" => {
            let p = split_ws(v);
            let axis = |t: &str, horizontal: bool| -> Option<Dim> {
                Some(match t.to_ascii_lowercase().as_str() {
                    "left" if horizontal => Dim::Percent(0.0),
                    "right" if horizontal => Dim::Percent(100.0),
                    "top" if !horizontal => Dim::Percent(0.0),
                    "bottom" if !horizontal => Dim::Percent(100.0),
                    "center" => Dim::Percent(50.0),
                    _ => parse_length(t, cx)?,
                })
            };
            st.transform_origin = (axis(p.first()?, true)?, axis(p.get(1).map(|s| s.as_str()).unwrap_or("center"), false)?);
        }
        "object-fit" => st.object_fit = ObjectFit::parse(v)?,
        "content" => st.content = parse_content(v)?,
        "counter-reset" => st.counter_reset = parse_counter_ops(v, 0)?,
        "counter-increment" => st.counter_increment = parse_counter_ops(v, 1)?,
        "counter-set" => st.counter_set = parse_counter_ops(v, 0)?,

        // ----- text -----
        "font-family" => {
            let fams: Vec<String> = split_commas(v)
                .iter()
                .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
                .filter(|f| !f.is_empty())
                .collect();
            if fams.is_empty() {
                return None;
            }
            st.font_family = fams.into();
        }
        "font-size" => st.font_size = parse_font_size(v, pcx, parent.font_size)?,
        "font-weight" => st.font_weight = parse_font_weight(v, parent.font_weight)?,
        "font-style" => st.font_style = FontStyle::parse(v)?,
        "font" => {
            // [style] [weight] size[/line-height] family
            let toks = split_ws(v);
            let mut i = 0;
            let mut style = FontStyle::Normal;
            let mut weight = 400;
            while i < toks.len() {
                let t = &toks[i];
                if let Some(s) = FontStyle::parse(t).filter(|s| *s != FontStyle::Normal) {
                    style = s;
                } else if let Some(w) = parse_font_weight(t, parent.font_weight).filter(|_| t.as_str() != "normal") {
                    weight = w;
                } else if matches!(t.to_ascii_lowercase().as_str(), "normal" | "small-caps") {
                } else {
                    break;
                }
                i += 1;
            }
            let size_tok = toks.get(i)?;
            let (size_s, lh) = match size_tok.split_once('/') {
                Some((a, b)) => (a.to_string(), Some(b.to_string())),
                None => (size_tok.clone(), None),
            };
            let size = parse_font_size(&size_s, pcx, parent.font_size)?;
            let family_str = toks[i + 1..].join(" ");
            if family_str.is_empty() {
                return None;
            }
            st.font_style = style;
            st.font_weight = weight;
            st.font_size = size;
            if let Some(lh) = lh {
                st.line_height = parse_line_height(&lh, &LengthContext { font_size: size, ..*cx })?;
            }
            let fams: Vec<String> = split_commas(&family_str).iter().map(|f| f.trim_matches(|c| c == '"' || c == '\'').to_string()).collect();
            st.font_family = fams.into();
        }
        "line-height" => st.line_height = parse_line_height(v, cx)?,
        "letter-spacing" => st.letter_spacing = if v.eq_ignore_ascii_case("normal") { 0.0 } else { parse_px(v, cx)? },
        "word-spacing" => st.word_spacing = if v.eq_ignore_ascii_case("normal") { 0.0 } else { parse_px(v, cx)? },
        "text-align" => st.text_align = TextAlign::parse(v)?,
        "writing-mode" => {
            st.writing_mode = match v.to_ascii_lowercase().as_str() {
                "horizontal-tb" => WritingMode::HorizontalTb,
                "vertical-rl" | "sideways-rl" => WritingMode::VerticalRl,
                "vertical-lr" | "sideways-lr" => WritingMode::VerticalLr,
                _ => return None,
            }
        }
        "direction" => {
            st.direction = match v.to_ascii_lowercase().as_str() {
                "ltr" => Direction::Ltr,
                "rtl" => Direction::Rtl,
                _ => return None,
            }
        }
        "inline-size" | "block-size" => {
            let physical = if (name == "inline-size") != st.writing_mode.is_vertical() { "width" } else { "height" };
            return apply_inner(st, parent, physical, v, cx, pcx);
        }
        "text-decoration" | "text-decoration-line" => {
            // The shorthand resets colour, style and thickness; the longhand keeps them.
            let mut d = if name == "text-decoration" { TextDecoration::default() } else { TextDecoration { underline: false, line_through: false, overline: false, ..st.text_decoration } };
            for t in split_ws(v) {
                let lower = t.to_ascii_lowercase();
                match lower.as_str() {
                    "underline" => d.underline = true,
                    "line-through" => d.line_through = true,
                    "overline" => d.overline = true,
                    "none" => {}
                    "blink" | "spelling-error" | "grammar-error" => {}
                    _ if name == "text-decoration-line" => return None,
                    "auto" | "from-font" => d.thickness = None,
                    s if DecorationStyle::parse(s).is_some() => d.style = DecorationStyle::parse(s)?,
                    _ => {
                        if let Some(th) = parse_decoration_thickness(&t, cx) {
                            d.thickness = Some(th);
                        } else {
                            d.color = Some(Color::parse(&t, st.color)?);
                        }
                    }
                }
            }
            st.text_decoration = d;
        }
        "-webkit-text-stroke-width" | "text-stroke-width" => st.text_stroke_width = parse_border_width(v, cx)?,
        "-webkit-text-stroke-color" | "text-stroke-color" => st.text_stroke_color = if v.eq_ignore_ascii_case("currentcolor") { None } else { Some(Color::parse(v, st.color)?) },
        "-webkit-text-stroke" | "text-stroke" => {
            let (mut w, mut c) = (0.0, None);
            for t in split_ws(v) {
                if let Some(x) = parse_border_width(&t, cx) {
                    w = x;
                } else if !t.eq_ignore_ascii_case("currentcolor") {
                    c = Some(Color::parse(&t, st.color)?);
                }
            }
            st.text_stroke_width = w;
            st.text_stroke_color = c;
        }
        "font-feature-settings" => {
            let mut out = Vec::new();
            if !v.eq_ignore_ascii_case("normal") {
                for part in split_commas(v) {
                    let toks = split_ws(&part);
                    let tag = toks.first()?.trim_matches(|c| c == '"' || c == '\'');
                    let b = tag.as_bytes();
                    if b.len() != 4 || !b.iter().all(|c| (0x20..=0x7e).contains(c)) {
                        return None;
                    }
                    let val = match toks.get(1).map(|t| t.to_ascii_lowercase()) {
                        None => 1,
                        Some(t) if t == "on" => 1,
                        Some(t) if t == "off" => 0,
                        Some(t) => t.parse::<u32>().ok()?,
                    };
                    out.push(([b[0], b[1], b[2], b[3]], val));
                }
            }
            st.font_features.settings = out;
        }
        "font-variant-numeric" => st.font_features.numeric = parse_variant_numeric(v)?,
        "font-variant-ligatures" => st.font_features.ligatures = parse_variant_ligatures(v)?,
        "font-variant-caps" => st.font_features.caps = parse_variant_caps(v)?,
        "font-kerning" => {
            st.font_features.kerning = match v.to_ascii_lowercase().as_str() {
                "none" => vec![(*b"kern", 0)],
                "normal" => vec![(*b"kern", 1)],
                "auto" => Vec::new(),
                _ => return None,
            }
        }
        "font-variant" => {
            // Each keyword belongs to exactly one longhand; `normal` resets them all.
            let (mut lig, mut num, mut caps) = (Vec::new(), Vec::new(), Vec::new());
            let lower = v.to_ascii_lowercase();
            if lower != "normal" {
                for t in split_ws(&lower) {
                    if let Some(f) = parse_variant_ligatures(&t) {
                        lig.extend(f);
                    } else if let Some(f) = parse_variant_numeric(&t) {
                        num.extend(f);
                    } else if let Some(f) = parse_variant_caps(&t) {
                        caps.extend(f);
                    } else if !matches!(t.as_str(), "historical-forms" | "full-width" | "proportional-width" | "ruby" | "sub" | "super" | "position") {
                        return None;
                    }
                }
            }
            st.font_features.ligatures = lig;
            st.font_features.numeric = num;
            st.font_features.caps = caps;
        }
        "text-decoration-color" => st.text_decoration.color = if v.eq_ignore_ascii_case("currentcolor") { None } else { Some(Color::parse(v, st.color)?) },
        "text-decoration-style" => st.text_decoration.style = DecorationStyle::parse(v)?,
        "text-decoration-thickness" => {
            st.text_decoration.thickness = match v.to_ascii_lowercase().as_str() {
                "auto" | "from-font" => None,
                _ => Some(parse_decoration_thickness(v, cx)?),
            }
        }
        "text-underline-offset" => {
            st.text_underline_offset = if v.eq_ignore_ascii_case("auto") {
                None
            } else {
                match parse_length(v, cx)? {
                    d @ (Dim::Px(_) | Dim::Percent(_)) => Some(d),
                    _ => return None,
                }
            }
        }
        "text-decoration-skip-ink" | "text-underline-position" | "text-decoration-skip" => {}
        "text-transform" => st.text_transform = TextTransform::parse(v)?,
        "white-space" => st.white_space = WhiteSpace::parse(v)?,
        "word-break" => st.word_break = WordBreak::parse(v)?,
        "text-wrap-style" => st.text_wrap_style = TextWrapStyle::parse(v)?,
        "color-scheme" => st.color_scheme = ColorScheme::parse(v)?,
        "vertical-align" => {
            st.vertical_align = match VerticalAlign::parse(v) {
                Some(a) => a,
                None => match parse_length(v, cx)? {
                    Dim::Px(_) | Dim::Percent(_) | Dim::Calc(..) => VerticalAlign::Baseline,
                    _ => return None,
                },
            }
        }
        "overflow-wrap" | "word-wrap" => st.overflow_wrap = OverflowWrap::parse(v)?,
        "hyphens" | "-webkit-hyphens" => st.hyphens = Hyphens::parse(v)?,
        "mix-blend-mode" => st.mix_blend_mode = BlendMode::parse_css(v)?,
        "isolation" => {
            st.isolation = match v.to_ascii_lowercase().as_str() {
                "isolate" => true,
                "auto" => false,
                _ => return None,
            }
        }
        "background-blend-mode" => st.background_blend_mode = split_commas(v).iter().map(|m| BlendMode::parse_css(m)).collect::<Option<_>>()?,
        "background-clip" | "-webkit-background-clip" => st.background_clip = split_commas(v).iter().map(|m| BackgroundClip::parse(m)).collect::<Option<_>>()?,
        "-webkit-text-fill-color" => {
            st.text_fill_color = if v.eq_ignore_ascii_case("currentcolor") { None } else { Some(Color::parse(v, st.color)?) };
        }
        "resize" => st.resize = Resize::parse(v)?,
        "accent-color" => st.accent_color = if v.eq_ignore_ascii_case("auto") { None } else { Some(Color::parse(v, st.color)?) },
        // `text-wrap-mode` is `white-space`'s wrapping half: nowrap collapses spaces and stays on one line.
        "text-wrap-mode" => match v.trim().to_ascii_lowercase().as_str() {
            "wrap" => st.white_space = with_wrap_mode(st.white_space, true),
            "nowrap" => st.white_space = with_wrap_mode(st.white_space, false),
            _ => return None,
        },
        // Shorthand: `text-wrap: [wrap | nowrap] || [auto | balance | pretty | stable]`.
        "text-wrap" => {
            let (mut mode, mut style) = (None, None);
            for t in v.split_whitespace() {
                match t.to_ascii_lowercase().as_str() {
                    "wrap" | "nowrap" if mode.is_none() => mode = Some(t.eq_ignore_ascii_case("nowrap")),
                    k if style.is_none() && TextWrapStyle::parse(k).is_some() => style = TextWrapStyle::parse(k),
                    _ => return None,
                }
            }
            if mode.is_none() && style.is_none() {
                return None;
            }
            st.white_space = with_wrap_mode(st.white_space, mode != Some(true));
            st.text_wrap_style = style.unwrap_or(TextWrapStyle::Auto);
        }
        "border-collapse" => st.border_collapse = BorderCollapse::parse(v)?,
        "border-spacing" => {
            let parts: Vec<f32> = v.split_whitespace().map(|t| parse_length(t, cx).and_then(Dim::px).filter(|p| *p >= 0.0)).collect::<Option<_>>()?;
            st.border_spacing = match parts.as_slice() {
                [a] => [*a, *a],
                [a, b] => [*a, *b],
                _ => return None,
            };
        }
        "container-type" => st.container_type = ContainerType::parse(v)?,
        "container-name" => {
            let n = v.trim().trim_matches(|c| c == '"' || c == '\'');
            st.container_name = if n.eq_ignore_ascii_case("none") || n.is_empty() { None } else { Some(n.to_string()) };
        }
        "container" => {
            // Split the shorthand on whitespace; first token may be the name, the rest the type.
            let mut type_found = false;
            for tok in v.split_whitespace() {
                if let Some(t) = ContainerType::parse(tok) {
                    st.container_type = t;
                    type_found = true;
                } else {
                    let n = tok.trim_matches(|c| c == '"' || c == '\'');
                    if !n.is_empty() && !n.eq_ignore_ascii_case("none") {
                        st.container_name = Some(n.to_string());
                    }
                }
            }
            let _ = type_found;
        }
        "-webkit-line-clamp" | "line-clamp" => {
            st.line_clamp = if v.trim().eq_ignore_ascii_case("none") { None } else { v.trim().parse::<u32>().ok() };
        }
        "list-style-type" => {
            st.list_style_type = ListStyleType::parse(v)?;
            st.list_style_none = st.list_style_type == ListStyleType::None;
        }
        // Shorthand: `list-style: <type> || <position> || <image>` (images are ignored).
        "list-style" => {
            let (mut ty, mut pos) = (None, None);
            for t in v.split_whitespace() {
                if let Some(p) = ListStylePosition::parse(t) {
                    pos = Some(p);
                } else if let Some(k) = ListStyleType::parse(t) {
                    ty = Some(k);
                } else if !t.starts_with("url(") {
                    return None;
                }
            }
            st.list_style_type = ty.unwrap_or_default();
            st.list_style_position = pos.unwrap_or_default();
            st.list_style_none = st.list_style_type == ListStyleType::None;
        }
        "list-style-position" => st.list_style_position = ListStylePosition::parse(v)?,
        "scroll-behavior" => st.scroll_behavior = ScrollBehavior::parse(v)?,
        "anchor-name" => {
            let t = v.trim();
            st.anchor_name = if t.eq_ignore_ascii_case("none") {
                Vec::new()
            } else {
                let names: Vec<String> = split_commas(t).iter().map(|n| n.trim().to_string()).collect();
                if names.iter().any(|n| !n.starts_with("--")) {
                    return None;
                }
                names
            };
        }
        "position-anchor" => {
            let t = v.trim();
            st.position_anchor = if t.eq_ignore_ascii_case("auto") || t.eq_ignore_ascii_case("none") {
                None
            } else if t.starts_with("--") {
                Some(t.to_string())
            } else {
                return None;
            };
        }
        "position-area" | "inset-area" => st.position_area = if v.trim().eq_ignore_ascii_case("none") { None } else { Some(crate::style::parse_position_area(v)?) },
        "position-try-fallbacks" | "position-try" => {
            let mut t = v.trim();
            // `position-try: <order>? <fallbacks>`.
            for order in ["normal", "most-width", "most-height", "most-block-size", "most-inline-size"] {
                if let Some(rest) = t.strip_prefix(order) {
                    if rest.is_empty() || rest.starts_with(' ') {
                        t = rest.trim();
                    }
                }
            }
            st.position_try = if t.is_empty() || t.eq_ignore_ascii_case("none") {
                Vec::new()
            } else {
                let mut out = Vec::new();
                for item in split_commas(t) {
                    let item = item.trim().to_ascii_lowercase();
                    let toks: Vec<&str> = item.split_whitespace().collect();
                    if toks.iter().all(|k| k.starts_with("flip-") || k.starts_with("--")) {
                        let mut o = crate::style::AnchorTry::default();
                        for k in &toks {
                            match *k {
                                "flip-block" => o.flip_y = true,
                                "flip-inline" => o.flip_x = true,
                                "flip-start" => {
                                    o.flip_x = true;
                                    o.flip_y = true;
                                }
                                // Named `@position-try` rules are not supported: skip them.
                                _ => {}
                            }
                        }
                        if o.flip_x || o.flip_y {
                            out.push(o);
                        }
                    } else {
                        let inner = strip_func(&item, "position-area").unwrap_or(&item);
                        out.push(crate::style::AnchorTry { area: Some(crate::style::parse_position_area(inner)?), ..Default::default() });
                    }
                }
                out
            };
        }
        "perspective" => st.perspective = if v.trim().eq_ignore_ascii_case("none") { None } else { Some(parse_px(v, cx).filter(|d| *d >= 0.0)?) },
        "perspective-origin" => st.perspective_origin = parse_bg_position(&split_ws(v), cx)?,
        "backface-visibility" | "-webkit-backface-visibility" => st.backface_visibility = BackfaceVisibility::parse(v)?,
        "transform-style" => st.transform_style = TransformStyle::parse(v)?,
        "object-position" => st.object_position = parse_bg_position(&split_ws(v), cx)?,
        "text-indent" => {
            let len = split_ws(v).into_iter().find(|t| !t.eq_ignore_ascii_case("hanging") && !t.eq_ignore_ascii_case("each-line"))?;
            st.text_indent = parse_length(&len, cx)?;
        }
        "border-image-source" => st.border_image.source = if v.trim().eq_ignore_ascii_case("none") { None } else { Some(parse_background_image(v, st.color, cx)?) },
        "border-image-slice" => (st.border_image.slice, st.border_image.fill) = parse_border_image_slice(v)?,
        "border-image-width" => st.border_image.width = parse_border_image_quad(v, cx, true)?,
        "border-image-outset" => st.border_image.outset = parse_border_image_quad(v, cx, false)?,
        "border-image-repeat" => st.border_image.repeat = parse_border_image_repeat(v)?,
        // Shorthand: `<source> || <slice> [/ <width> | / <width>? / <outset>]? || <repeat>`.
        "border-image" => {
            let mut bi = BorderImage::default();
            if !v.trim().eq_ignore_ascii_case("none") {
                let (mut rest, mut reps) = (Vec::new(), Vec::new());
                for t in split_ws(v) {
                    if BorderImageRepeat::parse(&t).is_some() {
                        reps.push(t);
                    } else if t.eq_ignore_ascii_case("none") {
                    } else if t.contains('(') && !t.starts_with("calc(") {
                        bi.source = Some(parse_background_image(&t, st.color, cx)?);
                    } else {
                        rest.push(t);
                    }
                }
                if !reps.is_empty() {
                    bi.repeat = parse_border_image_repeat(&reps.join(" "))?;
                }
                let rest = rest.join(" ");
                let mut parts = rest.split('/').map(str::trim);
                if let Some(sl) = parts.next().filter(|p| !p.is_empty()) {
                    (bi.slice, bi.fill) = parse_border_image_slice(sl)?;
                }
                if let Some(w) = parts.next().filter(|p| !p.is_empty()) {
                    bi.width = parse_border_image_quad(w, cx, true)?;
                }
                if let Some(o) = parts.next().filter(|p| !p.is_empty()) {
                    bi.outset = parse_border_image_quad(o, cx, false)?;
                }
                if parts.next().is_some() {
                    return None;
                }
            }
            st.border_image = bi;
        }
        // Hints with no visual effect here: validated and accepted so the cascade and
        // `CSS.supports()` treat them as known.
        "will-change" | "contain" | "content-visibility" | "transition-behavior" | "overscroll-behavior" | "overscroll-behavior-x" | "overscroll-behavior-y" | "scrollbar-gutter" | "print-color-adjust" | "-webkit-print-color-adjust" | "forced-color-adjust" | "-webkit-tap-highlight-color" | "-webkit-font-smoothing" | "-moz-osx-font-smoothing" | "text-rendering" | "font-smooth" | "anchor-scope" | "position-visibility" | "position-try-order" => {
            if v.trim().is_empty() {
                return None;
            }
        }
        "appearance" | "-webkit-appearance" | "-moz-appearance" => st.appearance = Appearance::parse(v).unwrap_or(Appearance::Auto),
        "scrollbar-width" => st.scrollbar_width = ScrollbarWidth::parse(v)?,
        "scrollbar-color" => {
            let t = v.trim();
            st.scrollbar_color = if t.eq_ignore_ascii_case("auto") {
                None
            } else {
                let parts = split_ws(t);
                if parts.len() != 2 {
                    return None;
                }
                Some((Color::parse(&parts[0], st.color)?, Color::parse(&parts[1], st.color)?))
            };
        }
        "background-attachment" => st.background_attachment = split_commas(v).iter().map(|m| BackgroundAttachment::parse(m)).collect::<Option<_>>()?,
        "text-overflow" => st.text_overflow_ellipsis = matches!(v.to_ascii_lowercase().as_str(), "ellipsis"),
        "text-shadow" => st.text_shadow = parse_text_shadows(v, st.color, cx)?,
        "filter" => st.filter = parse_filter_ops(v, st.color, cx)?,
        "backdrop-filter" | "-webkit-backdrop-filter" => st.backdrop_filter = parse_filter_ops(v, st.color, cx)?,
        "shape-outside" => {
            if v.get(..4).is_some_and(|prefix| prefix.eq_ignore_ascii_case("url(")) {
                let url = v[4..].strip_suffix(')')?.trim();
                let url = if url.starts_with(['\'', '"']) {
                    let quote = url.chars().next()?;
                    url.strip_prefix(quote)?.strip_suffix(quote)?
                } else {
                    if url.contains(['(', ')']) || url.contains(char::is_whitespace) { return None; }
                    url
                };
                if url.is_empty() { return None; }
                st.shape_image = Some(url.to_owned());
                st.shape_outside = ClipPath::None;
            } else {
                st.shape_outside = parse_clip_path(v, cx)?;
                st.shape_image = None;
            }
        }
        "shape-image-threshold" => st.shape_image_threshold = parse_factor(v)?.clamp(0.0, 1.0),
        "clip-path" => st.clip_path = parse_clip_path(v, cx)?,
        "mask-image" | "-webkit-mask-image" => {
            st.mask_image = None;
            st.mask_gradient = None;
            if !v.trim().eq_ignore_ascii_case("none") {
                // The first layer: a gradient, or an image `url()`.
                let layers = parse_background_images(v, st.color, cx)?;
                match layers.into_iter().next()? {
                    BackgroundImage::Url(u) => st.mask_image = Some(u),
                    g => st.mask_gradient = Some(g),
                }
            }
        }
        "mask" | "-webkit-mask" => {
            // Same grammar as a `background` layer (image, position / size, repeat).
            if v.trim().eq_ignore_ascii_case("none") {
                st.mask_image = None;
                st.mask_gradient = None;
            } else {
                // Mask-only keywords (mode, composite) are not part of the background grammar.
                let kept: Vec<String> = split_ws(v)
                    .into_iter()
                    .filter(|t| !matches!(t.to_ascii_lowercase().as_str(), "alpha" | "luminance" | "match-source" | "add" | "subtract" | "intersect" | "exclude" | "no-clip"))
                    .collect();
                let mut bg = ComputedStyle::default();
                apply_inner(&mut bg, &ComputedStyle::default(), "background", &kept.join(" "), cx, cx)?;
                st.mask_image = None;
                st.mask_gradient = None;
                match bg.background_images.first().cloned() {
                    Some(BackgroundImage::Url(u)) => st.mask_image = Some(u),
                    Some(g) => st.mask_gradient = Some(g),
                    None => return None,
                }
                st.mask_size = bg.background_size.first().copied().unwrap_or(BackgroundSize::Auto);
                st.mask_position = bg.background_position.first().copied().unwrap_or((Dim::Percent(0.0), Dim::Percent(0.0)));
                st.mask_repeat = bg.background_repeat.first().copied().unwrap_or(BackgroundRepeat::Repeat);
            }
        }
        "mask-size" | "-webkit-mask-size" => st.mask_size = parse_bg_size(split_commas(v).first()?, cx)?,
        "mask-position" | "-webkit-mask-position" => st.mask_position = parse_bg_position(&split_ws(split_commas(v).first()?), cx)?,
        "mask-repeat" | "-webkit-mask-repeat" => st.mask_repeat = parse_bg_repeat(split_commas(v).first()?)?,
        "mask-mode" | "mask-composite" | "-webkit-mask-composite" | "mask-origin" | "mask-clip" | "-webkit-mask-clip" | "-webkit-mask-origin" | "mask-type" => {}

        // ----- motion -----
        "transition" => st.transitions = parse_transitions(v)?,
        "transition-property" | "transition-duration" | "transition-timing-function" | "transition-delay" => {
            let list = split_commas(v);
            if st.transitions.is_empty() {
                st.transitions = vec![Transition { property: "all".into(), duration: 0.0, delay: 0.0, timing: TimingFunction::ease() }];
            }
            while st.transitions.len() < list.len() {
                let last = st.transitions.last().cloned()?;
                st.transitions.push(last);
            }
            for (i, item) in list.iter().enumerate() {
                let t = &mut st.transitions[i];
                match name {
                    "transition-property" => t.property = item.to_ascii_lowercase(),
                    "transition-duration" => t.duration = parse_time(item)?,
                    "transition-delay" => t.delay = parse_time(item)?,
                    _ => t.timing = parse_timing(item)?,
                }
            }
        }
        "animation" => {
            st.animations = parse_animations(v)?;
            // The shorthand resets the timeline and range longhands.
            st.animation_timeline.clear();
            st.animation_range.clear();
        }
        "animation-timeline" => {
            let mut out = Vec::new();
            for item in split_commas(v) {
                // `scroll()`/`view()` with no arguments.
                let item = match item.trim() {
                    t if t.ends_with("()") => format!("{}( )", &t[..t.len() - 2]),
                    t => t.to_string(),
                };
                let t = item.as_str();
                let lower = t.to_ascii_lowercase();
                out.push(if lower == "auto" {
                    AnimTimeline::Auto
                } else if lower == "none" {
                    AnimTimeline::None
                } else if t.starts_with("--") {
                    AnimTimeline::Named(t.to_string())
                } else if let Some(args) = strip_func(t, "scroll") {
                    let (mut source, mut axis) = (0u8, 0u8);
                    for k in split_ws(args).into_iter().filter(|k| !k.is_empty()) {
                        match k.to_ascii_lowercase().as_str() {
                            "nearest" => source = 0,
                            "root" => source = 1,
                            "self" => source = 2,
                            k => axis = parse_timeline_axis(k)?,
                        }
                    }
                    AnimTimeline::Scroll { source, axis }
                } else if let Some(args) = strip_func(t, "view") {
                    let (mut axis, mut inset) = (0u8, Vec::new());
                    for k in split_ws(args).into_iter().filter(|k| !k.is_empty()) {
                        if let Some(a) = parse_timeline_axis(&k) {
                            axis = a;
                        } else if k.eq_ignore_ascii_case("auto") {
                            inset.push(Dim::Px(0.0));
                        } else {
                            inset.push(parse_length(&k, cx)?);
                        }
                    }
                    let start = inset.first().copied().unwrap_or(Dim::Px(0.0));
                    AnimTimeline::View { axis, inset: [start, inset.get(1).copied().unwrap_or(start)] }
                } else {
                    return None;
                });
            }
            st.animation_timeline = out;
        }
        "animation-range" | "animation-range-start" | "animation-range-end" => {
            let mut out = Vec::new();
            for (i, item) in split_commas(v).iter().enumerate() {
                let toks = split_ws(item);
                // Read `<name>? <offset>?` pairs.
                let mut pts: Vec<(Option<u8>, Option<Dim>)> = Vec::new();
                for k in &toks {
                    if let Some(n) = parse_range_name(k) {
                        pts.push((Some(n), None));
                    } else {
                        let d = parse_length(k, cx)?;
                        match pts.last_mut() {
                            Some((_, off @ None)) => *off = Some(d),
                            _ => pts.push((None, Some(d))),
                        }
                    }
                }
                let point = |p: &(Option<u8>, Option<Dim>), end: bool| RangePoint {
                    name: p.0.unwrap_or(0),
                    offset: p.1.unwrap_or(Dim::Percent(if end { 100.0 } else { 0.0 })),
                };
                let prev = st.animation_range.get(i).copied().unwrap_or((RangePoint::START, RangePoint::END));
                out.push(match (name, pts.as_slice()) {
                    ("animation-range-start", [p]) => (point(p, false), prev.1),
                    ("animation-range-end", [p]) => (prev.0, point(p, true)),
                    // A lone name covers that whole range.
                    ("animation-range", [p @ (Some(n), None)]) => (point(p, false), RangePoint { name: *n, offset: Dim::Percent(100.0) }),
                    ("animation-range", [p]) => (point(p, false), RangePoint::END),
                    ("animation-range", [a, b]) => (point(a, false), point(b, true)),
                    _ => return None,
                });
            }
            st.animation_range = out;
        }
        "scroll-timeline" | "view-timeline" | "scroll-timeline-name" | "view-timeline-name" | "scroll-timeline-axis" | "view-timeline-axis" => {
            let list = if name.starts_with("scroll") { &mut st.scroll_timeline } else { &mut st.view_timeline };
            let items = split_commas(v);
            if name.ends_with("-axis") {
                for (i, item) in items.iter().enumerate() {
                    let ax = parse_timeline_axis(item)?;
                    if let Some(e) = list.get_mut(i) {
                        e.1 = ax;
                    }
                }
            } else if items.len() == 1 && items[0].trim().eq_ignore_ascii_case("none") {
                list.clear();
            } else {
                let mut out = Vec::new();
                for item in &items {
                    let toks = split_ws(item);
                    let n = toks.first().filter(|t| t.starts_with("--"))?.clone();
                    let ax = match toks.get(1) {
                        Some(a) if !name.ends_with("-name") => parse_timeline_axis(a)?,
                        _ => 0,
                    };
                    out.push((n, ax));
                }
                *list = out;
            }
        }
        "scroll-snap-type" => {
            let toks: Vec<String> = split_ws(v).iter().map(|t| t.to_ascii_lowercase()).collect();
            st.scroll_snap_type = match toks.first().map(String::as_str) {
                Some("none") => None,
                Some(a) => {
                    let axis = match a {
                        "x" | "inline" => 1,
                        "y" | "block" => 2,
                        "both" => 3,
                        _ => return None,
                    };
                    let mandatory = match toks.get(1).map(String::as_str) {
                        None | Some("proximity") => false,
                        Some("mandatory") => true,
                        _ => return None,
                    };
                    Some((axis, mandatory))
                }
                None => return None,
            };
        }
        "scroll-snap-align" => {
            let kw = |k: &str| -> Option<u8> {
                Some(match k.to_ascii_lowercase().as_str() {
                    "none" => 0,
                    "start" => 1,
                    "center" => 2,
                    "end" => 3,
                    _ => return None,
                })
            };
            let toks = split_ws(v);
            let b = kw(toks.first()?)?;
            let i = match toks.get(1) { Some(t) => kw(t)?, None => b };
            st.scroll_snap_align = (b, i);
        }
        "scroll-snap-stop" => st.scroll_snap_stop = match v.trim().to_ascii_lowercase().as_str() {
            "always" => true,
            "normal" => false,
            _ => return None,
        },
        "font-variation-settings" => {
            let t = v.trim();
            if t.eq_ignore_ascii_case("normal") {
                st.font_variations.clear();
            } else {
                let mut out: Vec<([u8; 4], f32)> = Vec::new();
                for item in split_commas(t) {
                    let toks = split_ws(&item);
                    let [tag, val] = toks.as_slice() else { return None };
                    let tag = tag.trim_matches(|c| c == '"' || c == '\'');
                    let b = tag.as_bytes();
                    if b.len() != 4 || !b.iter().all(|c| (0x20..0x7f).contains(c)) {
                        return None;
                    }
                    let value = parse_number(val)?;
                    let tag = [b[0], b[1], b[2], b[3]];
                    out.retain(|(t, _)| *t != tag);
                    out.push((tag, value));
                }
                st.font_variations = out;
            }
        }
        "font-optical-sizing" => {}
        "timeline-scope" | "view-timeline-inset" | "scroll-start" | "scroll-initial-target" | "view-transition-class" => {}
        "view-transition-name" => {
            let t = v.trim();
            st.view_transition_name = match t.to_ascii_lowercase().as_str() {
                "none" => None,
                "auto" | "match-element" => Some("auto".to_string()),
                _ if t.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') && !t.is_empty() => Some(t.to_string()),
                _ => return None,
            };
        }
        n if n.starts_with("scroll-margin") || n.starts_with("scroll-padding") => {
            let padding = n.starts_with("scroll-padding");
            let base = if padding { "scroll-padding" } else { "scroll-margin" };
            let suffix = n.strip_prefix(base)?;
            let sides: &[usize] = match suffix {
                "" => &[0, 1, 2, 3],
                "-top" | "-block-start" => &[0],
                "-right" | "-inline-end" => &[1],
                "-bottom" | "-block-end" => &[2],
                "-left" | "-inline-start" => &[3],
                "-block" => &[0, 2],
                "-inline" => &[3, 1],
                _ => return None,
            };
            let parts = split_ws(v);
            let vals: Vec<Dim> = parts
                .iter()
                .map(|p| if padding && p.eq_ignore_ascii_case("auto") { Some(Dim::Px(0.0)) } else { parse_length(p, cx) })
                .collect::<Option<_>>()?;
            let pick: Vec<Dim> = if suffix.is_empty() {
                match vals.len() {
                    1 => vec![vals[0]; 4],
                    2 => vec![vals[0], vals[1], vals[0], vals[1]],
                    3 => vec![vals[0], vals[1], vals[2], vals[1]],
                    4 => vals.clone(),
                    _ => return None,
                }
            } else {
                sides.iter().enumerate().map(|(i, _)| vals.get(i).or(vals.first()).copied()).collect::<Option<_>>()?
            };
            for (k, side) in sides.iter().enumerate() {
                let d = pick[if suffix.is_empty() { *side } else { k }];
                if padding {
                    st.scroll_padding[*side] = d;
                } else {
                    st.scroll_margin[*side] = d.resolve(0.0).unwrap_or(0.0);
                }
            }
        }
        "animation-name" => {
            let names: Vec<String> = split_commas(v);
            if names.len() == 1 && names[0].eq_ignore_ascii_case("none") {
                st.animations.clear();
            } else {
                for (i, n) in names.iter().enumerate() {
                    if i >= st.animations.len() {
                        st.animations.push(AnimationSpec {
                            name: n.clone(),
                            duration: 0.0,
                            delay: 0.0,
                            timing: TimingFunction::ease(),
                            iterations: 1.0,
                            direction: AnimationDirection::Normal,
                            fill: FillMode::None,
                        });
                    } else {
                        st.animations[i].name = n.clone();
                    }
                }
            }
        }
        "animation-duration" | "animation-delay" | "animation-timing-function" | "animation-iteration-count" | "animation-direction" | "animation-fill-mode" => {
            for (i, item) in split_commas(v).iter().enumerate() {
                let a = st.animations.get_mut(i)?;
                match name {
                    "animation-duration" => a.duration = parse_time(item)?,
                    "animation-delay" => a.delay = parse_time(item)?,
                    "animation-timing-function" => a.timing = parse_timing(item)?,
                    "animation-iteration-count" => {
                        a.iterations = if item.eq_ignore_ascii_case("infinite") { f32::INFINITY } else { parse_number(item)? }
                    }
                    "animation-direction" => a.direction = parse_direction(item)?,
                    _ => a.fill = parse_fill(item)?,
                }
            }
        }
        _ => return None,
    }
    Some(())
}

fn non_negative(d: Dim) -> Option<Dim> {
    match d {
        Dim::Px(v) | Dim::Percent(v) if v < 0.0 => None,
        d => Some(d),
    }
}

fn side_index(name: &str) -> Option<usize> {
    ["top", "right", "bottom", "left"].iter().position(|s| name.contains(&format!("-{s}")))
}

fn parse_font_size(v: &str, pcx: &LengthContext, parent_size: f32) -> Option<f32> {
    let lower = v.to_ascii_lowercase();
    let kw = match lower.as_str() {
        "xx-small" => Some(9.0),
        "x-small" => Some(10.0),
        "small" => Some(13.0),
        "medium" => Some(16.0),
        "large" => Some(18.0),
        "x-large" => Some(24.0),
        "xx-large" => Some(32.0),
        "smaller" => Some(parent_size / 1.2),
        "larger" => Some(parent_size * 1.2),
        _ => None,
    };
    if kw.is_some() {
        return kw;
    }
    match parse_length(v, pcx)? {
        Dim::Px(p) if p >= 0.0 => Some(p),
        Dim::Percent(p) if p >= 0.0 => Some(parent_size * p / 100.0),
        d @ (Dim::Calc(..) | Dim::Clamp(..) | Dim::Blend(..)) => d.resolve(parent_size).filter(|r| *r >= 0.0),
        _ => None,
    }
}

fn parse_font_weight(v: &str, parent: u16) -> Option<u16> {
    match v.to_ascii_lowercase().as_str() {
        "normal" => Some(400),
        "bold" => Some(700),
        "bolder" => Some(if parent < 400 { 400 } else if parent < 600 { 700 } else { 900 }),
        "lighter" => Some(if parent > 750 { 700 } else if parent > 550 { 400 } else { 100 }),
        n => n.parse::<u16>().ok().filter(|w| (1..=1000).contains(w)),
    }
}

fn parse_line_height(v: &str, cx: &LengthContext) -> Option<LineHeight> {
    if v.eq_ignore_ascii_case("normal") {
        return Some(LineHeight::Normal);
    }
    if let Some(n) = parse_number(v) {
        return (n >= 0.0).then_some(LineHeight::Number(n));
    }
    match parse_length(v, cx)? {
        Dim::Px(p) if p >= 0.0 => Some(LineHeight::Px(p)),
        Dim::Percent(p) if p >= 0.0 => Some(LineHeight::Px(cx.font_size * p / 100.0)),
        d @ (Dim::Calc(..) | Dim::Clamp(..) | Dim::Blend(..)) => d.resolve(cx.font_size).filter(|r| *r >= 0.0).map(LineHeight::Px),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// grid
// ---------------------------------------------------------------------------------------------

fn parse_track(t: &str, cx: &LengthContext) -> Option<TrackSize> {
    let lower = t.to_ascii_lowercase();
    match lower.as_str() {
        "auto" => return Some(TrackSize::Auto),
        "min-content" => return Some(TrackSize::MinContent),
        "max-content" => return Some(TrackSize::MaxContent),
        _ => {}
    }
    if let Some(inner) = strip_func(t, "minmax") {
        let parts = split_commas(inner);
        if parts.len() != 2 {
            return None;
        }
        return Some(TrackSize::MinMax(Box::new(parse_track(&parts[0], cx)?), Box::new(parse_track(&parts[1], cx)?)));
    }
    if let Some(inner) = strip_func(t, "fit-content") {
        return match parse_length(inner, cx)? {
            Dim::Px(p) => Some(TrackSize::FitContent(p)),
            _ => None,
        };
    }
    if let Some(n) = lower.strip_suffix("fr") {
        return n.trim().parse::<f32>().ok().filter(|n| *n >= 0.0).map(TrackSize::Fr);
    }
    match parse_length(t, cx)? {
        Dim::Px(p) => Some(TrackSize::Px(p)),
        Dim::Percent(p) => Some(TrackSize::Percent(p)),
        Dim::Auto => Some(TrackSize::Auto),
        // Mixed calc()/min()/max()/clamp() resolve in layout against the container size.
        d @ (Dim::Calc(..) | Dim::Clamp(..) | Dim::Blend(..)) => Some(TrackSize::Calc(d)),
        Dim::FitContent => None,
    }
}

fn parse_track_list(v: &str, cx: &LengthContext) -> Option<Vec<TrackItem>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for tok in split_ws(v) {
        if tok.starts_with('[') && tok.ends_with(']') {
            continue; // named lines are accepted and ignored
        }
        if let Some(inner) = strip_func(&tok, "repeat") {
            let (count, rest) = inner.split_once(',')?;
            let count = match count.trim().to_ascii_lowercase().as_str() {
                "auto-fill" => RepeatCount::AutoFill,
                "auto-fit" => RepeatCount::AutoFit,
                n => RepeatCount::Count(n.parse().ok().filter(|n| *n > 0)?),
            };
            let tracks: Vec<TrackSize> = split_ws(rest).iter().filter(|t| !t.starts_with('[')).map(|t| parse_track(t, cx)).collect::<Option<_>>()?;
            if tracks.is_empty() {
                return None;
            }
            out.push(TrackItem::Repeat(count, tracks));
        } else {
            out.push(TrackItem::Single(parse_track(&tok, cx)?));
        }
    }
    Some(out)
}

fn parse_grid_line(v: &str) -> Option<GridLine> {
    let v = v.trim().to_ascii_lowercase();
    if v == "auto" {
        return Some(GridLine::Auto);
    }
    if let Some(n) = v.strip_prefix("span") {
        return n.trim().parse::<u16>().ok().filter(|n| *n > 0).map(GridLine::Span);
    }
    v.parse::<i16>().ok().filter(|n| *n != 0).map(GridLine::Line)
}

fn parse_grid_placement(v: &str) -> Option<(GridLine, GridLine)> {
    match v.split_once('/') {
        Some((a, b)) => Some((parse_grid_line(a)?, parse_grid_line(b)?)),
        None => {
            let a = parse_grid_line(v)?;
            Some((a, GridLine::Auto))
        }
    }
}

fn is_area_ident(s: &str) -> bool {
    if s.is_empty() || s == "." {
        return s == ".";
    }
    if s.eq_ignore_ascii_case("auto") || s.eq_ignore_ascii_case("none") {
        return false;
    }
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' || c == '-' || !c.is_ascii() => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii())
}

/// Parse `grid-template-areas`: a sequence of quoted strings, each a whitespace-separated
/// row of area names (`.` = empty). All rows must have the same column count.
fn parse_grid_template_areas(v: &str) -> Option<Vec<Vec<String>>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let toks = split_ws(v);
    if toks.is_empty() {
        return None;
    }
    let mut out: Vec<Vec<String>> = Vec::new();
    for tok in &toks {
        let t = tok.trim();
        let inner = if (t.starts_with('"') && t.ends_with('"') || t.starts_with('\'') && t.ends_with('\'')) && t.len() >= 2 {
            &t[1..t.len() - 1]
        } else {
            return None;
        };
        let row: Vec<String> = inner.split_whitespace().map(|s| s.to_string()).collect();
        if row.is_empty() {
            return None;
        }
        for name in &row {
            if !is_area_ident(name) {
                return None;
            }
        }
        out.push(row);
    }
    let cols = out[0].len();
    if out.iter().any(|r| r.len() != cols) {
        return None;
    }
    Some(out)
}

/// Parse `grid-area`: either a single area name (`header`) or explicit
/// `row-start / column-start [/ row-end [/ column-end]]` placement.
fn parse_grid_area(v: &str, st: &mut ComputedStyle) -> Option<()> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("auto") {
        st.grid_area = None;
        st.grid_column = (GridLine::Auto, GridLine::Auto);
        st.grid_row = (GridLine::Auto, GridLine::Auto);
        return Some(());
    }
    if v.contains('/') {
        let parts: Vec<String> = v.split('/').map(|s| s.trim().to_string()).collect();
        if parts.len() > 4 || parts.is_empty() {
            return None;
        }
        let lines: Vec<GridLine> = parts.iter().map(|p| parse_grid_line(p)).collect::<Option<_>>()?;
        let (rs, cs, re, ce) = match lines.len() {
            1 => (lines[0], GridLine::Auto, GridLine::Auto, GridLine::Auto),
            2 => (lines[0], lines[1], GridLine::Auto, GridLine::Auto),
            3 => (lines[0], lines[1], lines[2], GridLine::Auto),
            _ => (lines[0], lines[1], lines[2], lines[3]),
        };
        st.grid_row = (rs, re);
        st.grid_column = (cs, ce);
        st.grid_area = None;
        return Some(());
    }
    if !is_area_ident(v) || v == "." {
        return None;
    }
    st.grid_area = Some(v.to_string());
    st.grid_column = (GridLine::Auto, GridLine::Auto);
    st.grid_row = (GridLine::Auto, GridLine::Auto);
    Some(())
}

// ---------------------------------------------------------------------------------------------
// backgrounds, shadows, transforms
// ---------------------------------------------------------------------------------------------

fn parse_bg_size(v: &str, cx: &LengthContext) -> Option<BackgroundSize> {
    let lower = v.to_ascii_lowercase();
    match lower.as_str() {
        "auto" => Some(BackgroundSize::Auto),
        "cover" => Some(BackgroundSize::Cover),
        "contain" => Some(BackgroundSize::Contain),
        _ => {
            let p = split_ws(v);
            let a = parse_length(p.first()?, cx)?;
            let b = p.get(1).map(|s| parse_length(s, cx)).unwrap_or(Some(Dim::Auto))?;
            Some(BackgroundSize::Explicit(a, b))
        }
    }
}

/// Expand one to four values to top, right, bottom, left (the margin rule).
fn quad<T: Copy>(v: &[T]) -> Option<[T; 4]> {
    Some(match *v {
        [a] => [a, a, a, a],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    })
}

fn parse_border_image_slice(v: &str) -> Option<([BorderImageValue; 4], bool)> {
    let mut fill = false;
    let mut vals = Vec::new();
    for t in split_ws(v) {
        if t.eq_ignore_ascii_case("fill") {
            fill = true;
        } else if let Some(p) = t.strip_suffix('%') {
            vals.push(BorderImageValue::Dim(Dim::Percent(p.parse::<f32>().ok().filter(|p| *p >= 0.0)?)));
        } else {
            vals.push(BorderImageValue::Number(t.parse::<f32>().ok().filter(|n| *n >= 0.0)?));
        }
    }
    Some((quad(&vals)?, fill))
}

fn parse_border_image_quad(v: &str, cx: &LengthContext, allow_auto: bool) -> Option<[BorderImageValue; 4]> {
    let vals: Vec<BorderImageValue> = split_ws(v)
        .iter()
        .map(|t| {
            if allow_auto && t.eq_ignore_ascii_case("auto") {
                Some(BorderImageValue::Auto)
            } else if let Ok(n) = t.parse::<f32>() {
                (n >= 0.0).then_some(BorderImageValue::Number(n))
            } else {
                parse_length(t, cx).map(BorderImageValue::Dim)
            }
        })
        .collect::<Option<_>>()?;
    quad(&vals)
}

fn parse_border_image_repeat(v: &str) -> Option<[BorderImageRepeat; 2]> {
    let r: Vec<BorderImageRepeat> = split_ws(v).iter().map(|t| BorderImageRepeat::parse(t)).collect::<Option<_>>()?;
    match r[..] {
        [a] => Some([a, a]),
        [a, b] => Some([a, b]),
        _ => None,
    }
}

/// `content`: `none`/`normal`, or a list of strings, `counter()`, `counters()` and quote
/// keywords (alternative text after `/` is dropped). Counters become placeholders the box
/// tree fills in; `attr()` was already substituted by the cascade.
fn parse_content(v: &str) -> Option<Option<String>> {
    let t = v.trim();
    if matches!(t.to_ascii_lowercase().as_str(), "none" | "normal") {
        return Some(None);
    }
    let mut out = String::new();
    for tok in split_ws(t) {
        if tok == "/" {
            break;
        }
        let lower = tok.to_ascii_lowercase();
        if tok.len() >= 2 && (tok.starts_with('"') && tok.ends_with('"') || tok.starts_with('\'') && tok.ends_with('\'')) {
            out.push_str(&unescape_css_string(&tok[1..tok.len() - 1]));
        } else if lower == "open-quote" {
            out.push('\u{201C}');
        } else if lower == "close-quote" {
            out.push('\u{201D}');
        } else if lower == "no-open-quote" || lower == "no-close-quote" {
        } else if let Some(inner) = strip_func(&tok, "counter") {
            let parts = split_commas(inner);
            let style = parts.get(1).map(|s| s.trim().to_string()).unwrap_or_else(|| "decimal".into());
            ListStyleType::parse(&style)?;
            out.push(COUNTER_OPEN);
            out.push_str(parts.first()?.trim());
            out.push(COUNTER_SEP);
            out.push(COUNTER_SEP);
            out.push_str(&style);
            out.push(COUNTER_CLOSE);
        } else if let Some(inner) = strip_func(&tok, "counters") {
            let parts = split_commas(inner);
            let sep = parts.get(1)?.trim();
            if !(sep.len() >= 2 && (sep.starts_with('"') || sep.starts_with('\''))) {
                return None;
            }
            let style = parts.get(2).map(|s| s.trim().to_string()).unwrap_or_else(|| "decimal".into());
            ListStyleType::parse(&style)?;
            out.push(COUNTER_OPEN);
            out.push_str(parts.first()?.trim());
            out.push(COUNTER_SEP);
            out.push_str(&unescape_css_string(&sep[1..sep.len() - 1]));
            out.push(COUNTER_SEP);
            out.push_str(&style);
            out.push(COUNTER_CLOSE);
            // A `counters()` placeholder is told apart by a leading separator mark.
            let at = out.rfind(COUNTER_OPEN).unwrap();
            out.insert(at + COUNTER_OPEN.len_utf8(), '*');
        } else {
            return None;
        }
    }
    Some(Some(out))
}

/// `\a` and friends in CSS strings: hex escapes and escaped characters.
fn unescape_css_string(s: &str) -> String {
    if !s.contains('\\') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 && it.peek().is_some_and(|h| h.is_ascii_hexdigit()) {
            hex.push(it.next().unwrap());
        }
        if hex.is_empty() {
            if let Some(n) = it.next() {
                out.push(n);
            }
        } else {
            if it.peek() == Some(&' ') {
                it.next();
            }
            out.push(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{FFFD}'));
        }
    }
    out
}

/// `counter-reset` / `-increment` / `-set`: `none` or `name [integer]` pairs.
fn parse_counter_ops(v: &str, default: i32) -> Option<Vec<(String, i32)>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out: Vec<(String, i32)> = Vec::new();
    for t in split_ws(v) {
        if let Ok(n) = t.parse::<i32>() {
            out.last_mut()?.1 = n;
        } else if t.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '-') && !t.contains('(') {
            out.push((t.to_string(), default));
        } else {
            return None;
        }
    }
    Some(out)
}

fn parse_background_images(v: &str, cur: Color, cx: &LengthContext) -> Option<Vec<BackgroundImage>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    split_commas(v).iter().map(|l| parse_background_image(l, cur, cx)).collect()
}

// ---------------------------------------------------------------------------------------------
// filter, text-shadow, clip-path, mask (approved subsets)
// ---------------------------------------------------------------------------------------------

/// Parse a `filter` / `backdrop-filter` value: `none` or a whitespace-separated list of
/// `blur()`, `brightness()`, `contrast()`, `saturate()`, `grayscale()`, `invert()`, `sepia()`,
/// `opacity()`, `hue-rotate()` and `drop-shadow()`. Anything else (`url()`) is invalid.
fn parse_filter_ops(v: &str, cur: Color, cx: &LengthContext) -> Option<Vec<FilterOp>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for tok in split_ws(v) {
        let open = tok.find('(')?;
        let name = tok[..open].to_ascii_lowercase();
        let inner = tok[open + 1..].strip_suffix(')')?.trim();
        out.push(match name.as_str() {
            "blur" => FilterOp::Blur(if inner.is_empty() { 0.0 } else { parse_px(inner, cx).filter(|b| *b >= 0.0)? }),
            "brightness" => FilterOp::Brightness(factor_or_one(inner)?),
            "contrast" => FilterOp::Contrast(factor_or_one(inner)?),
            "saturate" => FilterOp::Saturate(factor_or_one(inner)?),
            "grayscale" => FilterOp::Grayscale(factor_or_one(inner)?.clamp(0.0, 1.0)),
            "invert" => FilterOp::Invert(factor_or_one(inner)?.clamp(0.0, 1.0)),
            "sepia" => FilterOp::Sepia(factor_or_one(inner)?.clamp(0.0, 1.0)),
            "opacity" => FilterOp::Opacity(factor_or_one(inner)?.clamp(0.0, 1.0)),
            "hue-rotate" => FilterOp::HueRotate(if inner.is_empty() || inner == "0" { 0.0 } else { parse_angle(inner)? }),
            // `drop-shadow(<color>? <dx> <dy> <blur>?)`: one shadow, no spread, no inset.
            "drop-shadow" => {
                let sh = parse_text_shadows(inner, cur, cx)?;
                let [sh] = sh.as_slice() else { return None };
                FilterOp::DropShadow { dx: sh.dx, dy: sh.dy, sigma: sh.blur / 2.0, color: sh.color }
            }
            _ => return None,
        });
    }
    if out.is_empty() {
        return None;
    }
    Some(out)
}

/// A filter amount; an empty argument means the function's default of 1 (`grayscale()`).
fn factor_or_one(s: &str) -> Option<f32> {
    if s.trim().is_empty() {
        Some(1.0)
    } else {
        parse_factor(s)
    }
}

/// A bare number or percentage as a filter factor (`50%` = 0.5). Must be finite and ≥ 0.
fn parse_factor(s: &str) -> Option<f32> {
    let (n, u) = split_number(s)?;
    if !n.is_finite() || n < 0.0 {
        return None;
    }
    match u.as_str() {
        "" => Some(n),
        "%" => Some(n / 100.0),
        _ => None,
    }
}

/// Parse `text-shadow`: comma-separated `dx dy [blur] [color]` layers (no `inset`, no spread).
fn parse_text_shadows(v: &str, cur: Color, cx: &LengthContext) -> Option<Vec<Shadow>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for layer in split_commas(v) {
        let mut nums = Vec::new();
        let mut color = None;
        for t in split_ws(&layer) {
            if t.eq_ignore_ascii_case("inset") {
                return None;
            }
            if let Some(px) = parse_px(&t, cx) {
                nums.push(px);
            } else if let Some(c) = Color::parse(&t, cur) {
                color = Some(c);
            } else {
                return None;
            }
        }
        if nums.len() < 2 || nums.len() > 3 {
            return None;
        }
        out.push(Shadow {
            dx: nums[0],
            dy: nums[1],
            blur: nums.get(2).copied().unwrap_or(0.0).max(0.0),
            spread: 0.0,
            color: color.unwrap_or(cur),
            inset: false,
        });
    }
    Some(out)
}

/// Parse `clip-path`: `none` or one basic shape (`inset` / `circle` / `ellipse` / `polygon`).
fn parse_clip_path(v: &str, cx: &LengthContext) -> Option<ClipPath> {
    let v = v.trim();
    if v.eq_ignore_ascii_case("none") {
        return Some(ClipPath::None);
    }
    let open = v.find('(')?;
    let name = v[..open].trim().to_ascii_lowercase();
    let inner = v[open + 1..].strip_suffix(')')?.trim();
    match name.as_str() {
        "inset" => {
            // `inset(<1-4 lengths> [round ...])`: the corner radii are accepted and ignored.
            let shape = inner.split_whitespace().take_while(|t| !t.eq_ignore_ascii_case("round")).collect::<Vec<_>>().join(" ");
            let d = dims(&shape, cx, false, true).filter(|d| !d.is_empty())?;
            let d = box4(&d)?;
            Some(ClipPath::Inset { top: d[0], right: d[1], bottom: d[2], left: d[3] })        }
        "circle" => {
            let (r, pos) = match inner.split_once("at") {
                Some((r, p)) => (r.trim(), Some(p.trim())),
                None => (inner, None),
            };
            let r = parse_length(if r.is_empty() { "50%" } else { r.trim() }, cx).filter(|d| !matches!(d, Dim::Auto))?;
            let (cxp, cyp) = parse_clip_center(pos, cx)?;
            Some(ClipPath::Circle { r, cx: cxp, cy: cyp })
        }
        "ellipse" => {
            let (radii, pos) = match inner.split_once("at") {
                Some((r, p)) => (r.trim(), Some(p.trim())),
                None => (inner, None),
            };
            let rr = split_ws(radii);
            if rr.len() != 2 {
                return None;
            }
            let rx = parse_length(&rr[0], cx).filter(|d| !matches!(d, Dim::Auto))?;
            let ry = parse_length(&rr[1], cx).filter(|d| !matches!(d, Dim::Auto))?;
            let (cxp, cyp) = parse_clip_center(pos, cx)?;
            Some(ClipPath::Ellipse { rx, ry, cx: cxp, cy: cyp })
        }
        "polygon" => {
            let mut pts = Vec::new();
            for pair in split_commas(inner) {
                let xy = split_ws(&pair);
                if xy.len() != 2 {
                    return None;
                }
                let (x, y) = (parse_length(&xy[0], cx)?, parse_length(&xy[1], cx)?);
                if matches!(x, Dim::Auto) || matches!(y, Dim::Auto) {
                    return None;
                }
                pts.push((x, y));
            }
            if pts.len() < 3 {
                return None;
            }
            Some(ClipPath::Polygon(pts))
        }
        _ => None,
    }
}

/// Centre for `circle`/`ellipse` (`at <x> <y>`, each px or `%`); defaults to 50%/50%.
fn parse_clip_center(pos: Option<&str>, cx: &LengthContext) -> Option<(Dim, Dim)> {
    let Some(p) = pos else { return Some((Dim::Percent(50.0), Dim::Percent(50.0))) };
    let xy = split_ws(p);
    if xy.len() != 2 {
        return None;
    }
    let (x, y) = (parse_length(&xy[0], cx)?, parse_length(&xy[1], cx)?);
    if matches!(x, Dim::Auto) || matches!(y, Dim::Auto) {
        return None;
    }
    Some((x, y))
}

/// Extract the `url(...)` target from `mask-image` / `mask` values.
fn extract_mask_url(v: &str) -> Option<String> {
    let lower = v.to_ascii_lowercase();
    let mut i = 0;
    while let Some(pos) = lower[i..].find("url(") {
        let start = i + pos + 4;
        let rest = &v[start..];
        let Some(end) = rest.find(')') else { break };
        let url = rest[..end].trim().trim_matches(|c| c == '"' || c == '\'').trim();
        if !url.is_empty() {
            return Some(url.to_string());
        }
        i = start + end + 1;
    }
    None
}

/// `background-repeat`: one or two keywords. `space`/`round` tile like `repeat`.
fn parse_bg_repeat(v: &str) -> Option<BackgroundRepeat> {
    let toks: Vec<String> = split_ws(v).iter().map(|t| t.to_ascii_lowercase()).collect();
    let tiles = |t: &str| match t {
        "repeat" | "space" | "round" => Some(true),
        "no-repeat" => Some(false),
        _ => None,
    };
    match toks.as_slice() {
        [one] => match one.as_str() {
            "repeat-x" => Some(BackgroundRepeat::RepeatX),
            "repeat-y" => Some(BackgroundRepeat::RepeatY),
            t => Some(if tiles(t)? { BackgroundRepeat::Repeat } else { BackgroundRepeat::NoRepeat }),
        },
        [x, y] => Some(match (tiles(x)?, tiles(y)?) {
            (true, true) => BackgroundRepeat::Repeat,
            (true, false) => BackgroundRepeat::RepeatX,
            (false, true) => BackgroundRepeat::RepeatY,
            (false, false) => BackgroundRepeat::NoRepeat,
        }),
        _ => None,
    }
}

/// A `<position>` (background-position, gradient `at`): 1–4 values of keywords, lengths and
/// percentages. Keywords map to percentages; edge offsets from the far side
/// (`right 10px bottom 20%`) become `calc(100% - 10px)` ([`Dim::Calc`]).
pub(crate) fn parse_bg_position(toks: &[String], cx: &LengthContext) -> Option<(Dim, Dim)> {
    let kw = |t: &str| -> Option<(char, f32)> {
        match t.to_ascii_lowercase().as_str() {
            "left" => Some(('x', 0.0)),
            "right" => Some(('x', 100.0)),
            "top" => Some(('y', 0.0)),
            "bottom" => Some(('y', 100.0)),
            "center" => Some(('c', 50.0)),
            _ => None,
        }
    };
    let len = |t: &str| parse_length(t, cx).filter(|d| !matches!(d, Dim::Auto));
    match toks.len() {
        1 => {
            if let Some((axis, p)) = kw(&toks[0]) {
                return Some(match axis {
                    'y' => (Dim::Percent(50.0), Dim::Percent(p)),
                    'x' => (Dim::Percent(p), Dim::Percent(50.0)),
                    _ => (Dim::Percent(50.0), Dim::Percent(50.0)),
                });
            }
            Some((len(&toks[0])?, Dim::Percent(50.0)))
        }
        2 => {
            let a = kw(&toks[0]);
            let b = kw(&toks[1]);
            match (a, b) {
                (Some((ax, ap)), Some((bx, bp))) => {
                    // Keywords may come in either order (`top left`).
                    if ax == 'y' || bx == 'x' {
                        if ax == bx && ax != 'c' {
                            return None;
                        }
                        Some((Dim::Percent(bp), Dim::Percent(ap)))
                    } else {
                        Some((Dim::Percent(ap), Dim::Percent(bp)))
                    }
                }
                (Some((ax, ap)), None) => {
                    if ax == 'y' {
                        return None;
                    }
                    Some((Dim::Percent(ap), len(&toks[1])?))
                }
                (None, Some((bx, bp))) => {
                    if bx == 'x' {
                        return None;
                    }
                    Some((len(&toks[0])?, Dim::Percent(bp)))
                }
                (None, None) => Some((len(&toks[0])?, len(&toks[1])?)),
            }
        }
        3 | 4 => {
            // Edge + offset pairs: `right 10px bottom 20px`, `left 10% top`, …
            let mut x = None;
            let mut y = None;
            let mut i = 0;
            while i < toks.len() {
                let (axis, p) = kw(&toks[i])?;
                let off = toks.get(i + 1).and_then(|t| if kw(t).is_none() { len(t) } else { None });
                let v = match off {
                    None => Dim::Percent(p),
                    Some(o) => {
                        i += 1;
                        if p == 0.0 {
                            o
                        } else if p == 100.0 {
                            match o {
                                Dim::Percent(q) => Dim::Percent(100.0 - q),
                                Dim::Px(px) => Dim::Calc(100.0, -px),
                                _ => return None,
                            }
                        } else {
                            return None;
                        }
                    }
                };
                let axis = if axis == 'c' { if x.is_none() { 'x' } else { 'y' } } else { axis };
                if axis == 'x' {
                    if x.replace(v).is_some() {
                        return None;
                    }
                } else if y.replace(v).is_some() {
                    return None;
                }
                i += 1;
            }
            Some((x.unwrap_or(Dim::Percent(50.0)), y.unwrap_or(Dim::Percent(50.0))))
        }
        _ => None,
    }
}

/// Parse colour stops (and skip interpolation hints). `angular` stops (conic) take angles
/// or percentages and store them as fractions of a turn.
fn parse_gradient_stops(parts: &[String], cur: Color, angular: bool, cx: &LengthContext) -> Option<Vec<GradientStop>> {
    let mut stops = Vec::new();
    for p in parts {
        let toks = split_ws(p);
        if toks.is_empty() {
            return None;
        }
        // An interpolation hint is a lone position; approximate it by ignoring it.
        if toks.len() == 1 && Color::parse(&toks[0], cur).is_none() {
            if split_number(&toks[0]).is_some() {
                continue;
            }
            return None;
        }
        let (color_tok, pos_toks): (&String, Vec<&String>) = if let Some(c) = Color::parse(&toks[0], cur).map(|_| &toks[0]) {
            (c, toks[1..].iter().collect())
        } else {
            // Position before colour is not valid CSS, but tolerate `50% red`.
            (toks.last()?, toks[..toks.len() - 1].iter().collect())
        };
        let color = Color::parse(color_tok, cur)?;
        if pos_toks.len() > 2 {
            return None;
        }
        if pos_toks.is_empty() {
            stops.push(GradientStop { color, pos: None, px: None });
        }
        for t in pos_toks {
            let (n, u) = split_number(t)?;
            let stop = match u.as_str() {
                "%" => GradientStop { color, pos: Some(n / 100.0), px: None },
                _ if angular => GradientStop { color, pos: Some(parse_angle(t)? / std::f32::consts::TAU), px: None },
                "" if n == 0.0 => GradientStop { color, pos: Some(0.0), px: None },
                _ => {
                    let px = match parse_length(t, cx)? {
                        Dim::Px(px) => px,
                        _ => return None,
                    };
                    GradientStop { color, pos: None, px: Some(px) }
                }
            };
            stops.push(stop);
        }
    }
    if stops.len() < 2 {
        // A single stop is a solid fill.
        if stops.len() == 1 {
            let s = stops[0].clone();
            stops.push(s);
        } else {
            return None;
        }
    }
    Some(stops)
}

fn parse_background_image(v: &str, cur: Color, cx: &LengthContext) -> Option<BackgroundImage> {
    let v = v.trim();
    if let Some(inner) = strip_func(v, "url") {
        return Some(BackgroundImage::Url(inner.trim().trim_matches(|c| c == '"' || c == '\'').to_string()));
    }
    // A bare string is a URL inside `image-set()`.
    if v.len() >= 2 && (v.starts_with('"') && v.ends_with('"') || v.starts_with('\'') && v.ends_with('\'')) {
        return Some(BackgroundImage::Url(v[1..v.len() - 1].to_string()));
    }
    // `image-set()`: the 1x candidate (or the lowest resolution offered); `type()` filters
    // to formats the engine decodes.
    if let Some(inner) = strip_func(v, "image-set").or_else(|| strip_func(v, "-webkit-image-set")) {
        let mut best: Option<(f32, BackgroundImage)> = None;
        for cand in split_commas(inner) {
            let toks = split_ws(&cand);
            let img = parse_background_image(toks.first()?, cur, cx)?;
            let mut res = 1.0f32;
            let mut ok = true;
            for t in &toks[1..] {
                let lt = t.to_ascii_lowercase();
                if let Some(ty) = strip_func(&lt, "type") {
                    ok &= ["image/png", "image/jpeg", "image/gif", "image/webp", "image/svg+xml", "image/bmp"].contains(&ty.trim().trim_matches(|c| c == '"' || c == '\''));
                } else if let Some(n) = lt.strip_suffix("dppx").or_else(|| lt.strip_suffix('x')) {
                    res = n.parse().ok()?;
                } else if let Some(n) = lt.strip_suffix("dpi") {
                    res = n.parse::<f32>().ok()? / 96.0;
                } else {
                    return None;
                }
            }
            if !ok {
                continue;
            }
            let score = (res - 1.0).abs();
            if best.as_ref().map_or(true, |(s, _)| score < *s) {
                best = Some((score, img));
            }
        }
        return best.map(|b| b.1);
    }
    // `cross-fade()`: approximated by the most heavily weighted image.
    if let Some(inner) = strip_func(v, "cross-fade") {
        let parts = split_commas(inner);
        let n = parts.len() as f32;
        let mut best: Option<(f32, BackgroundImage)> = None;
        for p in &parts {
            let toks = split_ws(p);
            let (mut img, mut w) = (None, None);
            for t in &toks {
                if let Some(q) = t.strip_suffix('%').and_then(|q| q.parse::<f32>().ok()) {
                    w = Some(q);
                } else {
                    img = Some(parse_background_image(t, cur, cx).or_else(|| Color::parse(t, cur).and_then(|_| parse_background_image(&format!("linear-gradient({t}, {t})"), cur, cx)))?);
                }
            }
            let w = w.unwrap_or(100.0 / n);
            if best.as_ref().map_or(true, |(bw, _)| w > *bw) {
                best = Some((w, img?));
            }
        }
        return best.map(|b| b.1);
    }
    let lower_head = v.split('(').next().unwrap_or("").trim().to_ascii_lowercase();
    let (repeating, base) = match lower_head.strip_prefix("repeating-") {
        Some(b) => (true, b.to_string()),
        None => (false, lower_head.clone()),
    };
    let fname = lower_head.as_str();
    let inner = strip_func(v, fname)?;
    let mut parts = split_commas(inner);
    match base.as_str() {
        "linear-gradient" => {
            let mut angle = std::f32::consts::PI; // default: to bottom
            let mut corner = None;
            if let Some(first) = parts.first() {
                let l = first.to_ascii_lowercase();
                if let Some(dir) = l.strip_prefix("to ") {
                    let words: Vec<&str> = dir.split_whitespace().collect();
                    let (mut sx, mut sy) = (0i8, 0i8);
                    for w in &words {
                        match *w {
                            "left" if sx == 0 => sx = -1,
                            "right" if sx == 0 => sx = 1,
                            "top" if sy == 0 => sy = -1,
                            "bottom" if sy == 0 => sy = 1,
                            _ => return None,
                        }
                    }
                    angle = match (sx, sy) {
                        (0, -1) => 0.0,
                        (1, 0) => std::f32::consts::FRAC_PI_2,
                        (0, 1) => std::f32::consts::PI,
                        (-1, 0) => 3.0 * std::f32::consts::FRAC_PI_2,
                        (0, 0) => return None,
                        (x, y) => {
                            corner = Some([x, y]);
                            // Square-box angle; paint recomputes it for the real aspect ratio.
                            match (x, y) {
                                (1, -1) => std::f32::consts::FRAC_PI_4,
                                (1, 1) => 3.0 * std::f32::consts::FRAC_PI_4,
                                (-1, 1) => 5.0 * std::f32::consts::FRAC_PI_4,
                                _ => 7.0 * std::f32::consts::FRAC_PI_4,
                            }
                        }
                    };
                    parts.remove(0);
                } else if Color::parse(first, cur).is_none() && split_ws(first).len() == 1 && parse_angle(first).is_some() {
                    angle = parse_angle(first)?;
                    parts.remove(0);
                } else if l.starts_with("in ") {
                    // Colour-space interpolation hint: accepted, interpolation stays sRGB.
                    parts.remove(0);
                }
            }
            let stops = parse_gradient_stops(&parts, cur, false, cx)?;
            Some(BackgroundImage::LinearGradient { angle, stops, repeating, corner })
        }
        "radial-gradient" => {
            let mut circle = false;
            let mut size = RadialSize::FarthestCorner;
            let mut center = (Dim::Percent(50.0), Dim::Percent(50.0));
            if let Some(first) = parts.first() {
                let toks = split_ws(first);
                let is_prelude = toks.iter().any(|t| {
                    let l = t.to_ascii_lowercase();
                    matches!(l.as_str(), "circle" | "ellipse" | "at" | "closest-side" | "closest-corner" | "farthest-side" | "farthest-corner" | "in")
                }) || (Color::parse(&toks[0], cur).is_none() && parse_length(&toks[0], cx).is_some());
                if is_prelude {
                    let at = toks.iter().position(|t| t.eq_ignore_ascii_case("at"));
                    let (shape_toks, pos_toks) = match at {
                        Some(i) => (&toks[..i], Some(&toks[i + 1..])),
                        None => (&toks[..], None),
                    };
                    let mut lens = Vec::new();
                    let mut skip_space = false;
                    for t in shape_toks {
                        let l = t.to_ascii_lowercase();
                        if skip_space {
                            skip_space = false;
                            continue;
                        }
                        match l.as_str() {
                            "circle" => circle = true,
                            "ellipse" => circle = false,
                            "closest-side" => size = RadialSize::ClosestSide,
                            "closest-corner" => size = RadialSize::ClosestCorner,
                            "farthest-side" => size = RadialSize::FarthestSide,
                            "farthest-corner" => size = RadialSize::FarthestCorner,
                            "in" => skip_space = true,
                            _ => lens.push(parse_length(t, cx).filter(|d| !matches!(d, Dim::Auto))?),
                        }
                    }
                    match lens.as_slice() {
                        [] => {}
                        [r] => {
                            size = RadialSize::Explicit(*r, *r);
                            circle = true;
                        }
                        [a, b] => size = RadialSize::Explicit(*a, *b),
                        _ => return None,
                    }
                    if let Some(p) = pos_toks {
                        center = parse_bg_position(p, cx)?;
                    }
                    parts.remove(0);
                }
            }
            let stops = parse_gradient_stops(&parts, cur, false, cx)?;
            Some(BackgroundImage::RadialGradient { stops, circle, size, center, repeating })
        }
        "conic-gradient" => {
            let mut from = 0.0;
            let mut center = (Dim::Percent(50.0), Dim::Percent(50.0));
            if let Some(first) = parts.first() {
                let toks = split_ws(first);
                let lower0 = toks[0].to_ascii_lowercase();
                if lower0 == "from" || lower0 == "at" || lower0 == "in" {
                    let mut i = 0;
                    while i < toks.len() {
                        match toks[i].to_ascii_lowercase().as_str() {
                            "from" => {
                                from = parse_angle(toks.get(i + 1)?)?;
                                i += 2;
                            }
                            "at" => {
                                let end = toks[i + 1..].iter().position(|t| t.eq_ignore_ascii_case("in") || t.eq_ignore_ascii_case("from")).map(|e| i + 1 + e).unwrap_or(toks.len());
                                center = parse_bg_position(&toks[i + 1..end], cx)?;
                                i = end;
                            }
                            "in" => i += 2,
                            _ => return None,
                        }
                    }
                    parts.remove(0);
                }
            }
            let stops = parse_gradient_stops(&parts, cur, true, cx)?;
            Some(BackgroundImage::ConicGradient { stops, from, center, repeating })
        }
        _ => None,
    }
}

fn parse_shadows(v: &str, cur: Color, cx: &LengthContext) -> Option<Vec<Shadow>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for layer in split_commas(v) {
        let mut nums = Vec::new();
        let mut color = None;
        let mut inset = false;
        for t in split_ws(&layer) {
            if t.eq_ignore_ascii_case("inset") {
                inset = true;
            } else if let Some(px) = parse_px(&t, cx) {
                nums.push(px);
            } else if let Some(c) = Color::parse(&t, cur) {
                color = Some(c);
            } else {
                return None;
            }
        }
        if nums.len() < 2 || nums.len() > 4 {
            return None;
        }
        out.push(Shadow {
            dx: nums[0],
            dy: nums[1],
            blur: nums.get(2).copied().unwrap_or(0.0).max(0.0),
            spread: nums.get(3).copied().unwrap_or(0.0),
            color: color.unwrap_or(cur),
            inset,
        });
    }
    Some(out)
}

fn parse_transform(v: &str, cx: &LengthContext) -> Option<Vec<TransformOp>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for f in split_ws(v) {
        let open = f.find('(')?;
        let name = f[..open].to_ascii_lowercase();
        let inner = f[open + 1..].strip_suffix(')')?;
        let args = split_commas(inner);
        let num = |i: usize| args.get(i).and_then(|a| parse_number(a));
        let len = |i: usize| args.get(i).and_then(|a| parse_length(a, cx));
        out.push(match name.as_str() {
            "translate" => TransformOp::Translate(len(0)?, len(1).unwrap_or(Dim::Px(0.0))),
            "translatex" => TransformOp::Translate(len(0)?, Dim::Px(0.0)),
            "translatey" => TransformOp::Translate(Dim::Px(0.0), len(0)?),
            "scale" => {
                let x = num(0)?;
                TransformOp::Scale(x, num(1).unwrap_or(x))
            }
            "scalex" => TransformOp::Scale(num(0)?, 1.0),
            "scaley" => TransformOp::Scale(1.0, num(0)?),
            "rotate" | "rotatez" => TransformOp::Rotate(parse_angle(args.first()?)?),
            "rotatex" => TransformOp::Rotate3d(1.0, 0.0, 0.0, parse_angle(args.first()?)?),
            "rotatey" => TransformOp::Rotate3d(0.0, 1.0, 0.0, parse_angle(args.first()?)?),
            "rotate3d" => {
                if args.len() != 4 {
                    return None;
                }
                TransformOp::Rotate3d(num(0)?, num(1)?, num(2)?, parse_angle(&args[3])?)
            }
            "translatez" => TransformOp::Translate3d(Dim::Px(0.0), Dim::Px(0.0), parse_px(args.first()?, cx)?),
            "translate3d" => TransformOp::Translate3d(len(0)?, len(1)?, parse_px(args.get(2)?, cx)?),
            "scalez" => TransformOp::Scale3d(1.0, 1.0, num(0)?),
            "scale3d" => TransformOp::Scale3d(num(0)?, num(1)?, num(2)?),
            "perspective" => {
                let a = args.first()?.trim();
                TransformOp::Perspective(if a.eq_ignore_ascii_case("none") { 0.0 } else { parse_px(a, cx).filter(|d| *d >= 0.0)? })
            }
            "matrix3d" => {
                if args.len() != 16 {
                    return None;
                }
                let mut m = [0.0; 16];
                for (i, a) in args.iter().enumerate() {
                    m[i] = parse_number(a)?;
                }
                TransformOp::Matrix3d(m)
            }
            "skew" => TransformOp::Skew(parse_angle(args.first()?)?, args.get(1).and_then(|a| parse_angle(a)).unwrap_or(0.0)),
            "skewx" => TransformOp::Skew(parse_angle(args.first()?)?, 0.0),
            "skewy" => TransformOp::Skew(0.0, parse_angle(args.first()?)?),
            "matrix" => {
                if args.len() != 6 {
                    return None;
                }
                let mut m = [0.0; 6];
                for (i, a) in args.iter().enumerate() {
                    m[i] = parse_number(a)?;
                }
                TransformOp::Matrix(m)
            }
            _ => return None,
        });
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// motion
// ---------------------------------------------------------------------------------------------

pub fn parse_timing(v: &str) -> Option<TimingFunction> {
    let v = v.trim();
    let kind = match v.to_ascii_lowercase().as_str() {
        "ease" => TimingKind::CubicBezier(0.25, 0.1, 0.25, 1.0),
        "ease-in" => TimingKind::CubicBezier(0.42, 0.0, 1.0, 1.0),
        "ease-out" => TimingKind::CubicBezier(0.0, 0.0, 0.58, 1.0),
        "ease-in-out" => TimingKind::CubicBezier(0.42, 0.0, 0.58, 1.0),
        "linear" => TimingKind::Linear,
        "step-start" => TimingKind::Steps(1, true),
        "step-end" => TimingKind::Steps(1, false),
        _ => {
            if let Some(inner) = strip_func(v, "cubic-bezier") {
                let n: Vec<f32> = split_commas(inner).iter().map(|x| x.parse().ok()).collect::<Option<_>>()?;
                if n.len() != 4 {
                    return None;
                }
                TimingKind::CubicBezier(n[0], n[1], n[2], n[3])
            } else if let Some(inner) = strip_func(v, "steps") {
                let p = split_commas(inner);
                let n: u32 = p.first()?.parse().ok().filter(|n| *n > 0)?;
                TimingKind::Steps(n, p.get(1).map(|s| s.eq_ignore_ascii_case("start") || s == "jump-start").unwrap_or(false))
            } else {
                return None;
            }
        }
    };
    Some(TimingFunction { kind })
}

fn parse_direction(s: &str) -> Option<AnimationDirection> {
    match s.to_ascii_lowercase().as_str() {
        "normal" => Some(AnimationDirection::Normal),
        "reverse" => Some(AnimationDirection::Reverse),
        "alternate" => Some(AnimationDirection::Alternate),
        "alternate-reverse" => Some(AnimationDirection::AlternateReverse),
        _ => None,
    }
}

fn parse_fill(s: &str) -> Option<FillMode> {
    match s.to_ascii_lowercase().as_str() {
        "none" => Some(FillMode::None),
        "forwards" => Some(FillMode::Forwards),
        "backwards" => Some(FillMode::Backwards),
        "both" => Some(FillMode::Both),
        _ => None,
    }
}

fn parse_transitions(v: &str) -> Option<Vec<Transition>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for item in split_commas(v) {
        let mut t = Transition { property: "all".into(), duration: 0.0, delay: 0.0, timing: TimingFunction::ease() };
        let mut times = 0;
        for tok in split_ws(&item) {
            if let Some(time) = parse_time(&tok) {
                if times == 0 {
                    t.duration = time;
                } else {
                    t.delay = time;
                }
                times += 1;
            } else if let Some(tf) = parse_timing(&tok) {
                t.timing = tf;
            } else {
                t.property = tok.to_ascii_lowercase();
            }
        }
        out.push(t);
    }
    Some(out)
}

fn parse_animations(v: &str) -> Option<Vec<AnimationSpec>> {
    if v.trim().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for item in split_commas(v) {
        let mut a = AnimationSpec {
            name: String::new(),
            duration: 0.0,
            delay: 0.0,
            timing: TimingFunction::ease(),
            iterations: 1.0,
            direction: AnimationDirection::Normal,
            fill: FillMode::None,
        };
        let mut times = 0;
        for tok in split_ws(&item) {
            if let Some(time) = parse_time(&tok) {
                if times == 0 {
                    a.duration = time;
                } else {
                    a.delay = time;
                }
                times += 1;
            } else if let Some(tf) = parse_timing(&tok) {
                a.timing = tf;
            } else if tok.eq_ignore_ascii_case("infinite") {
                a.iterations = f32::INFINITY;
            } else if let Some(n) = parse_number(&tok) {
                a.iterations = n;
            } else if let Some(d) = parse_direction(&tok) {
                a.direction = d;
            } else if let Some(f) = parse_fill(&tok).filter(|_| !tok.eq_ignore_ascii_case("none")) {
                a.fill = f;
            } else if matches!(tok.to_ascii_lowercase().as_str(), "running" | "paused") {
            } else if tok.eq_ignore_ascii_case("auto") && times == 0 {
                // `auto` duration: 0s on the document timeline, the whole range on a scroll one.
                times += 1;
            } else {
                a.name = tok;
            }
        }
        if a.name.is_empty() {
            return None;
        }
        out.push(a);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(decl: &[(&str, &str)]) -> ComputedStyle {
        let parent = ComputedStyle::default();
        let mut st = ComputedStyle::inherit_from(&parent);
        let sc = StyleContext::default();
        for (n, v) in decl {
            apply_declaration(&mut st, &parent, n, v, &sc);
        }
        st
    }

    #[test]
    fn logical_margin_padding_inset() {
        let p = ComputedStyle::default();
        let sc = StyleContext::default();
        let mut s = ComputedStyle::default();
        assert!(apply_declaration(&mut s, &p, "margin-inline", "8px 16px", &sc));
        assert_eq!((s.margin[3], s.margin[1]), (Dim::Px(8.0), Dim::Px(16.0)));
        assert!(apply_declaration(&mut s, &p, "padding-block", "12px", &sc));
        assert_eq!((s.padding[0], s.padding[2]), (Dim::Px(12.0), Dim::Px(12.0)));
        assert!(apply_declaration(&mut s, &p, "margin-inline", "auto", &sc));
        assert_eq!((s.margin[3], s.margin[1]), (Dim::Auto, Dim::Auto));
        assert!(apply_declaration(&mut s, &p, "inset-inline-start", "4px", &sc));
        assert_eq!(s.inset[3], Dim::Px(4.0));
        let before = s.clone();
        assert!(!apply_declaration(&mut s, &p, "padding-inline", "4px bogus", &sc), "a bad part rejects the whole declaration");
        assert_eq!(s.padding, before.padding);
        assert!(apply_declaration(&mut s, &p, "margin-block", "initial", &sc));
        assert_eq!(s.margin[0], Dim::Px(0.0));
    }

    #[test]
    fn word_break_and_line_clamp_parse() {
        assert_eq!(apply(&[("word-break", "normal")]).word_break, WordBreak::Normal);
        assert_eq!(apply(&[("word-break", "break-all")]).word_break, WordBreak::BreakAll);
        assert_eq!(apply(&[("word-break", "keep-all")]).word_break, WordBreak::KeepAll);
        assert_eq!(apply(&[("text-wrap", "balance")]).text_wrap_style, TextWrapStyle::Balance);
        assert_eq!(apply(&[("text-wrap", "nowrap")]).white_space, WhiteSpace::NoWrap);
        assert_eq!(apply(&[("white-space", "pre"), ("text-wrap", "wrap pretty")]).white_space, WhiteSpace::PreWrap);
        assert_eq!(apply(&[("text-wrap", "wrap pretty")]).text_wrap_style, TextWrapStyle::Pretty);
        assert_eq!(apply(&[("text-wrap", "squish")]).text_wrap_style, TextWrapStyle::Auto, "invalid is ignored");
        assert_eq!(apply(&[("border-collapse", "collapse")]).border_collapse, BorderCollapse::Collapse);
        assert_eq!(apply(&[("border-spacing", "4px 2px")]).border_spacing, [4.0, 2.0]);
        assert_eq!(apply(&[("border-spacing", "3px")]).border_spacing, [3.0, 3.0]);
        // Inherited from parent.
        let parent = ComputedStyle { word_break: WordBreak::BreakAll, ..ComputedStyle::default() };
        let mut st = ComputedStyle::inherit_from(&parent);
        apply_declaration(&mut st, &parent, "font-size", "20px", &StyleContext::default());
        assert_eq!(st.word_break, WordBreak::BreakAll);
        assert_eq!(apply(&[("-webkit-line-clamp", "3")]).line_clamp, Some(3));
        assert_eq!(apply(&[("-webkit-line-clamp", "none")]).line_clamp, None);
    }

    #[test]
    fn box_shorthands() {
        let s = apply(&[("margin", "1px 2px 3px"), ("padding", "4px 8px")]);
        assert_eq!(s.margin, [Dim::Px(1.0), Dim::Px(2.0), Dim::Px(3.0), Dim::Px(2.0)]);
        assert_eq!(s.padding, [Dim::Px(4.0), Dim::Px(8.0), Dim::Px(4.0), Dim::Px(8.0)]);
    }

    #[test]
    fn border_shorthand_and_longhand_override() {
        let s = apply(&[("border", "2px solid red"), ("border-left-color", "blue")]);
        assert_eq!(s.border_width, [2.0; 4]);
        assert_eq!(s.border_color[0], Color::from_u8(255, 0, 0, 1.0));
        assert_eq!(s.border_color[3], Color::from_u8(0, 0, 255, 1.0));
        let none = apply(&[("border", "2px none red")]);
        assert_eq!(none.border_width, [0.0; 4]);
    }

    #[test]
    fn flex_shorthand_forms() {
        assert_eq!((apply(&[("flex", "1")]).flex_grow, apply(&[("flex", "1")]).flex_shrink), (1.0, 1.0));
        assert_eq!(apply(&[("flex", "1")]).flex_basis, Dim::Percent(0.0));
        let s = apply(&[("flex", "2 0 100px")]);
        assert_eq!((s.flex_grow, s.flex_shrink, s.flex_basis), (2.0, 0.0, Dim::Px(100.0)));
        assert_eq!(apply(&[("flex", "none")]).flex_shrink, 0.0);
    }

    #[test]
    fn invalid_values_are_ignored() {
        let s = apply(&[("width", "100px"), ("width", "banana"), ("display", "flex"), ("display", "blorp")]);
        assert_eq!(s.width, Dim::Px(100.0));
        assert_eq!(s.display, Display::Flex);
    }

    #[test]
    fn em_uses_own_font_size_but_font_size_uses_parent() {
        let mut parent = ComputedStyle::default();
        parent.font_size = 10.0;
        let mut st = ComputedStyle::inherit_from(&parent);
        let sc = StyleContext::default();
        apply_declaration(&mut st, &parent, "font-size", "2em", &sc);
        assert_eq!(st.font_size, 20.0);
        apply_declaration(&mut st, &parent, "padding", "1em", &sc);
        assert_eq!(st.padding[0], Dim::Px(20.0));
    }

    #[test]
    fn inherit_and_initial_keywords() {
        let mut parent = ComputedStyle::default();
        parent.background_color = Color::WHITE;
        let mut st = ComputedStyle::inherit_from(&parent);
        let sc = StyleContext::default();
        assert!(apply_declaration(&mut st, &parent, "background-color", "inherit", &sc));
        assert_eq!(st.background_color, Color::WHITE);
        assert!(apply_declaration(&mut st, &parent, "background-color", "initial", &sc));
        assert_eq!(st.background_color, Color::TRANSPARENT);
    }

    #[test]
    fn grid_tracks() {
        let s = apply(&[("grid-template-columns", "repeat(2, 1fr) 100px minmax(10px, auto)")]);
        assert_eq!(s.grid_template_columns.len(), 3);
        let s = apply(&[("grid-template-columns", "repeat(auto-fill, minmax(120px, 1fr))")]);
        assert!(matches!(s.grid_template_columns[0], TrackItem::Repeat(RepeatCount::AutoFill, _)));
    }

    #[test]
    fn shadows_gradients_transforms() {
        let s = apply(&[
            ("box-shadow", "0 2px 8px rgba(0,0,0,.5), inset 0 0 0 1px #fff"),
            ("background", "linear-gradient(to right, #000, #fff 50%) no-repeat"),
            ("transform", "translate(10px, 5%) rotate(45deg) scale(2)"),
        ]);
        assert_eq!(s.box_shadow.len(), 2);
        assert!(s.box_shadow[1].inset);
        assert!(matches!(s.background_images[0], BackgroundImage::LinearGradient { .. }));
        assert_eq!(s.transform.len(), 3);
    }

    #[test]
    fn transitions_and_animations() {
        let s = apply(&[("transition", "opacity .2s ease-in 50ms, color 1s"), ("animation", "spin 2s linear infinite alternate")]);
        assert_eq!(s.transitions.len(), 2);
        assert_eq!(s.transitions[0].delay, 0.05);
        assert_eq!(s.animations[0].name, "spin");
        assert!(s.animations[0].iterations.is_infinite());
        assert_eq!(s.animations[0].direction, AnimationDirection::Alternate);
    }

    #[test]
    fn font_shorthand() {
        let s = apply(&[("font", "italic bold 14px/20px Inter, sans-serif")]);
        assert_eq!((s.font_size, s.font_weight), (14.0, 700));
        assert_eq!(s.line_height, LineHeight::Px(20.0));
        assert_eq!(s.font_family.len(), 2);
    }

    #[test]
    fn grid_template_areas_parsing() {
        let s = apply(&[("grid-template-areas", "\"header header\" \"sidebar main\"")]);
        assert_eq!(s.grid_template_areas, vec![vec!["header".to_string(), "header".to_string()], vec!["sidebar".to_string(), "main".to_string()]]);
        let none = apply(&[("grid-template-areas", "none")]);
        assert!(none.grid_template_areas.is_empty());
        // Ragged rows are invalid: the declaration is ignored, keeping the previous value.
        let mut st = apply(&[("grid-template-areas", "\"a a\" \"b\"")]);
        assert!(st.grid_template_areas.is_empty(), "ragged areas rejected: {:?}", st.grid_template_areas);
        st = apply(&[("grid-template-areas", "\"a a\""), ("grid-template-areas", "\"b\" \"c d\"")]);
        assert_eq!(st.grid_template_areas, vec![vec!["a".to_string(), "a".to_string()]], "second invalid declaration ignored");
        // Unquoted rows are invalid.
        assert!(apply(&[("grid-template-areas", "header header")]).grid_template_areas.is_empty());
    }

    #[test]
    fn grid_area_placement() {
        let s = apply(&[("grid-area", "header")]);
        assert_eq!(s.grid_area.as_deref(), Some("header"));
        assert_eq!(s.grid_column, (GridLine::Auto, GridLine::Auto));
        let s = apply(&[("grid-area", "1 / 2 / 3 / 4")]);
        assert_eq!(s.grid_area, None);
        assert_eq!(s.grid_row, (GridLine::Line(1), GridLine::Line(3)));
        assert_eq!(s.grid_column, (GridLine::Line(2), GridLine::Line(4)));
        let s = apply(&[("grid-area", "auto")]);
        assert_eq!(s.grid_area, None);
        // Longhands clear a previous area name.
        let s = apply(&[("grid-area", "main"), ("grid-column-start", "2")]);
        assert_eq!(s.grid_area, None);
    }

    #[test]
    fn calc_mixed_widths_parse() {
        let s = apply(&[("width", "calc(100% - 20px)")]);
        assert_eq!(s.width, Dim::Calc(100.0, -20.0));
        assert_eq!(s.width.resolve(400.0), Some(380.0));
        let s = apply(&[("width", "calc(10px + 2em)")]);
        assert_eq!(s.width, Dim::Px(42.0), "2em at default 16px");
    }

    #[test]
    fn table_float_and_column_properties_parse() {
        // Every table keyword parses; layout collapses them to a grid-like form.
        for (kw, expect) in [
            ("table", Display::Table),
            ("inline-table", Display::InlineTable),
            ("table-caption", Display::TableCaption),
            ("table-column-group", Display::TableColumnGroup),
            ("table-column", Display::TableColumn),
            ("table-header-group", Display::TableHeaderGroup),
            ("table-row-group", Display::TableRowGroup),
            ("table-footer-group", Display::TableFooterGroup),
            ("table-row", Display::TableRow),
            ("table-cell", Display::TableCell),
            ("list-item", Display::ListItem),
        ] {
            assert_eq!(apply(&[("display", kw)]).display, expect, "{kw}");
        }
        // table-layout.
        assert_eq!(apply(&[("table-layout", "fixed")]).table_layout, TableLayout::Fixed);
        assert_eq!(apply(&[("table-layout", "AUTO")]).table_layout, TableLayout::Auto);
        assert_eq!(apply(&[("table-layout", "spaced")]).table_layout, TableLayout::Auto, "invalid value is ignored");
        // `width: fit-content` (the shrink-to-fit keyword); min/max keep lengths only.
        assert_eq!(apply(&[("width", "fit-content")]).width, Dim::FitContent);
        assert_eq!(apply(&[("height", "fit-content")]).height, Dim::FitContent);
        assert_eq!(apply(&[("width", "40px")]).width, Dim::Px(40.0));
        assert_eq!(apply(&[("max-width", "fit-content")]).max_width, Dim::Auto, "not a min/max value");
        // float / clear.
        let s = apply(&[("float", "left"), ("clear", "both")]);
        assert!(matches!(s.float, Float::Left) && matches!(s.clear, Clear::Both));
        assert!(matches!(apply(&[("float", "sideways")]).float, Float::None), "invalid float is ignored");
        assert!(matches!(apply(&[("clear", "all")]).clear, Clear::None), "invalid clear is ignored");
        // columns.
        assert_eq!(apply(&[("column-count", "3")]).column_count, Some(3));
        assert!(apply(&[("column-count", "0")]).column_count.is_none(), "zero columns rejected");
        assert!(apply(&[("column-count", "auto")]).column_count.is_none());
        let s = apply(&[("column-width", "12em")]);
        assert_eq!(s.column_width, Dim::Px(192.0), "12em at default 16px");
        let s = apply(&[("columns", "200px 2")]);
        assert_eq!((s.column_width, s.column_count), (Dim::Px(200.0), Some(2)));
        let s = apply(&[("columns", "2")]);
        assert_eq!(s.column_count, Some(2));
        assert!(apply(&[("columns", "banana")]).column_count.is_none());
        let s = apply(&[("column-span", "all")]);
        assert!(s.column_span_all);
        assert!(!apply(&[("column-span", "none")]).column_span_all);
        // Track counts: count wins; otherwise width derives a count against the basis.
        let counted = apply(&[("column-count", "3"), ("column-width", "200px")]);
        assert_eq!(counted.multicol_count(100.0), Some(3));
        assert_eq!(apply(&[("column-width", "200px")]).multicol_count(800.0), Some(4));
        assert_eq!(ComputedStyle::default().multicol_count(800.0), None);
        assert_eq!(apply(&[("column-count", "1")]).multicol_count(800.0), None, "one column is not multicol");
        // inherit / initial copy the new fields.
        let mut parent = ComputedStyle::default();
        parent.column_count = Some(2);
        let mut st = ComputedStyle::inherit_from(&parent);
        let sc = StyleContext::default();
        assert!(apply_declaration(&mut st, &parent, "column-count", "inherit", &sc));
        assert_eq!(st.column_count, Some(2));
        assert!(apply_declaration(&mut st, &parent, "float", "right", &sc));
        assert!(matches!(st.float, Float::Right));
        assert!(apply_declaration(&mut st, &parent, "float", "initial", &sc));
        assert!(matches!(st.float, Float::None));
    }
}

/// Parse `touch-action` into a pan/pinch bitmask (see `ComputedStyle::touch_action`).
pub fn parse_touch_action(v: &str) -> Option<u8> {
    let mut mask = 0u8;
    let mut any = false;
    for tok in v.split_whitespace() {
        any = true;
        match tok.to_ascii_lowercase().as_str() {
            "auto" | "manipulation" => return (v.split_whitespace().count() == 1).then_some(7),
            "none" => return (v.split_whitespace().count() == 1).then_some(0),
            "pan-x" | "pan-left" | "pan-right" => mask |= 1,
            "pan-y" | "pan-up" | "pan-down" => mask |= 2,
            "pinch-zoom" => mask |= 4,
            _ => return None,
        }
    }
    any.then_some(mask)
}
