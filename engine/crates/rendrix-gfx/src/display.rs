//! The display list: what to draw, in paint order, independent of how the GPU draws it.

use rendrix_css::animation::Matrix;
use rendrix_css::{BlendMode, Color, FilterOp};
use rendrix_layout::InlineContent;
use std::sync::Arc;

pub type ImageId = u32;

/// Canvas compositing: a `<canvas>` is one more textured quad — it reuses `Item::Image` with
/// this id, so the existing clip/transform/opacity flattening applies unchanged. Each visible
/// canvas binds its own texture, which may add **one batch per visible canvas** to
/// `Renderer::last_batches` (documented cost of the A3 subset; DOM content still batches as
/// before when no canvas is present).
pub fn canvas_image_id(node: u32) -> ImageId {
    0x8000_0000 | (node & 0x7FFF_FFFF)
}

/// The GPU texture a `<video>` element shows, keyed by node so each new frame overwrites the
/// previous picture instead of allocating a texture per frame (and so it never collides with
/// decoded-image ids, which count up from 1).
pub fn video_image_id(node: u32) -> ImageId {
    0xC000_0000 | (node & 0x7FFF_FFFF)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    None,
    Solid(Color),
    /// Angle in radians (CSS convention: 0 = to top). Up to four stops are rendered.
    Linear { angle: f32, stops: Vec<(Color, f32)> },
    Radial { stops: Vec<(Color, f32)> },
    /// A CSS gradient with any number of stops, in any of the three shapes, optionally
    /// repeating. Stops are `(colour, position)` with positions already fixed up
    /// (monotonic; fractions of the gradient line, or of a turn for conic).
    Gradient(Gradient),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    pub shape: GradientShape,
    pub stops: Vec<(Color, f32)>,
    /// `repeating-*-gradient`: the stop range tiles along the gradient line.
    pub repeating: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientShape {
    /// Angle in radians (0 = to top, clockwise); the line spans the rect like CSS.
    Linear { angle: f32 },
    /// Centre and radii in the same (logical, pre-transform) coordinates as the rect.
    Radial { center: [f32; 2], radii: [f32; 2] },
    /// Centre in rect coordinates; `from` in radians (0 = up, clockwise).
    Conic { center: [f32; 2], from: f32 },
}

/// A rectangle's border, with independent width, colour and style per side.
/// Side order is [top, right, bottom, left]. Style codes match the shader:
/// 0 = solid, 1 = dashed, 2 = dotted, 3 = double (double falls back to solid).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    pub widths: [f32; 4],
    pub colors: [Color; 4],
    pub styles: [u8; 4],
}

impl Border {
    pub fn solid(widths: [f32; 4], color: Color) -> Border {
        Border { widths, colors: [color; 4], styles: [0; 4] }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RectItem {
    /// x, y, width, height in logical pixels.
    pub rect: [f32; 4],
    /// Corner radii: top-left, top-right, bottom-right, bottom-left.
    pub radii: [f32; 4],
    pub fill: Fill,
    pub border: Option<Border>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShadowItem {
    /// The shadow shape (already offset and spread-expanded for outer shadows; the padding box for inset).
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    pub blur: f32,
    pub color: Color,
    pub inset: bool,
    /// For inset shadows: the "hole" the shadow is cast around (offset, spread-shrunk).
    pub hole: [f32; 4],
}

/// Two text items are equal when they show the same shaped content, not merely equal text.
#[derive(Debug, Clone)]
pub struct TextItem {
    pub content: Arc<InlineContent>,
    /// Top-left of the text box in logical pixels.
    pub x: f32,
    pub y: f32,
    /// Width the paragraph is laid out at.
    pub width: f32,
}

impl PartialEq for TextItem {
    fn eq(&self, o: &TextItem) -> bool {
        Arc::ptr_eq(&self.content, &o.content) && self.x == o.x && self.y == o.y && self.width == o.width
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageItem {
    pub image: ImageId,
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    /// Sub-rectangle of the image to show, in normalised UV (x, y, w, h).
    pub uv: [f32; 4],
}

/// A 3D scene viewport: the GPU scene registered under `scene_id` (the hosting
/// element's DOM id) composites into `rect`. Missing scenes paint nothing, so a
/// stale item is transparent, never wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene3DItem {
    pub scene_id: u64,
    /// Border-box rect in logical pixels.
    pub rect: [f32; 4],
}

/// How an isolated compositing layer is combined with its backdrop.
///
/// A layer is rendered into its own offscreen texture and composited as one quad. This is
/// the foundation for effects that need to read pixels (rather than fold into per-instance
/// factors): `backdrop-filter`, true `filter: blur()`, per-pixel `clip-path: polygon()` and
/// group opacity. Layers are opt-in: frames without one keep the single-draw-call fast path.
/// A per-layer alpha mask: `mask-image` cropped and sized to `rect`.
///
/// The mask is sampled once per composited pixel and multiplies the layer's
/// premultiplied colour. Pixels outside `rect` are fully transparent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaskInfo {
    /// Image uploaded through [`Renderer::upload_image_as`](crate::Renderer::upload_image_as).
    pub image: u64,
    /// Mask box in logical pixels relative to [`LayerInfo::rect`]'s origin. The mask
    /// image is stretched to fill it.
    pub rect: [f32; 4],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerInfo {
    /// Border box in logical pixels. The offscreen target is sized from its device-space AABB.
    pub rect: [f32; 4],
    /// Per-pixel alpha mask applied while compositing (`mask-image`). Any mask forces an
    /// offscreen pass, because the mask multiplies the resolved layer, not each draw.
    pub mask: Option<MaskInfo>,
    /// Border radius in logical pixels (applied when compositing the layer).
    pub radius: f32,
    /// Group opacity applied once to the whole composited layer.
    pub opacity: f32,
    /// Filters applied to the layer's own content (before it is composited).
    pub filter: Vec<FilterOp>,
    /// Filters applied to the backdrop *behind* the layer (`backdrop-filter`).
    pub backdrop: Vec<FilterOp>,
    /// Per-pixel clip polygon, points in logical pixels relative to `rect.xy`.
    /// Empty means no polygon clip.
    pub polygon: Vec<[f32; 2]>,
    /// How the composited layer combines with what is beneath it (`mix-blend-mode`, and the
    /// `source-in`/`destination-out` operators behind `background-clip: text` and text strokes).
    pub blend: BlendMode,
    /// Force an offscreen group even with no other effect (`isolation: isolate`), so blending
    /// inside it stays inside it.
    pub isolate: bool,
    /// A 3D transform with perspective: the content is drawn flat (in the coordinates of
    /// `rect`) and composited as a quad through this homography, row-major
    /// `[x', y', w] = H · [x, y, 1]`, into the parent's coordinates.
    pub projection: Option<[f32; 9]>,
    /// An application shader the layer's pixels go through before anything else here applies.
    pub effect: Option<Arc<crate::effects::Effect>>,
}

impl LayerInfo {
    /// True when this layer actually needs an offscreen pass (no redundant layers).
    pub fn needs_pass(&self) -> bool {
        // Group opacity alone is enough: children blend with each other first and the
        // isolated result composites once at `opacity`. Blur/backdrop/polygon read pixels
        // and likewise require an offscreen target.
        self.mask.is_some()
            || self.opacity < 1.0
            || !self.backdrop.is_empty()
            || self.filter.iter().any(|op| !op.is_instance_foldable())
            || !self.polygon.is_empty()
            || self.blend != BlendMode::Normal
            || self.isolate
            || self.projection.is_some()
            || self.effect.is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// Render everything up to the matching `PopLayer` into an offscreen texture and
    /// composite it with `LayerInfo`'s effects. Nested layers are supported.
    PushLayer(LayerInfo),
    PopLayer,
    Rect(RectItem),
    Shadow(ShadowItem),
    Text(TextItem),
    Image(ImageItem),
    Scene3D(Scene3DItem),
    /// Clip subsequent items to a rounded rectangle until the matching `PopClip`.
    PushClip { rect: [f32; 4], radius: f32 },
    /// Clip subsequent items to the ellipse inscribed in `rect` until `PopClip`.
    /// (`clip-path: circle()` / `ellipse()`; paint resolves centres/radii to a box.)
    PushEllipseClip { rect: [f32; 4] },
    PopClip,
    /// Multiply the current transform (logical pixels) until `PopTransform`.
    PushTransform(Matrix),
    PopTransform,
    /// Multiply alpha of everything drawn until `PopOpacity` (per-item, not an offscreen group).
    PushOpacity(f32),
    PopOpacity,
    /// Apply `filter` functions to subsequent items until `PopFilter`. Brightness and
    /// grayscale are exact pointwise factors. CSS `filter: blur()` goes through the
    /// offscreen `PushLayer` path (a true Gaussian in the composite shader); the flat-path
    /// offset-copy expansion here is only a fallback for blur that arrives without a layer.
    PushFilter(Vec<FilterOp>),
    PopFilter,
    /// `backdrop-filter` marker until `PopBackdrop`. CSS `backdrop-filter` is rendered by a
    /// real offscreen backdrop-filter pass via `PushLayer`; this marker only maintains the
    /// flat-path filter stack for items emitted outside a layer.
    PushBackdrop(Vec<FilterOp>),
    PopBackdrop,
}

#[derive(Debug, Clone)]
pub struct DisplayList {
    /// Optional to keep ordinary 2D documents allocation-free. Layer sublists
    /// and explicit snapshots share the scene data until the next write.
    pub scenes: Option<std::sync::Arc<crate::SceneStore>>,
    /// Logical viewport size.
    pub width: f32,
    pub height: f32,
    pub background: Color,
    pub items: Vec<Item>,
    /// Set when any [`Item::Scene3D`] is present; lets the renderer skip all 3D
    /// work (no store lock, no depth texture) on pure-2D frames.
    pub has_3d: bool,
    /// Set when any [`Item::PushLayer`] is present; lets the renderer skip all
    /// offscreen-target allocation on ordinary frames.
    pub has_layers: bool,
}

impl DisplayList {
    pub fn new(width: f32, height: f32, background: Color) -> Self {
        DisplayList { scenes: None, width, height, background, items: Vec::new(), has_3d: false, has_layers: false }
    }
    pub fn scenes_mut(&mut self) -> &mut crate::SceneStore {
        std::sync::Arc::make_mut(self.scenes.get_or_insert_with(Default::default))
    }

    pub fn push(&mut self, item: Item) {
        if matches!(item, Item::Scene3D(_)) {
            self.has_3d = true;
        }
        if matches!(item, Item::PushLayer(_)) {
            self.has_layers = true;
        }
        self.items.push(item);
    }
}
