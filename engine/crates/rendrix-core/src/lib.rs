//! Rendrix core: the engine that turns a DOM into pixels.
//!
//! `Engine::update` runs the pipeline: stylesheets → restyle → box tree → layout → display list.
//! Interaction (hit testing, scrolling, text editing) works against the geometry of the last frame.
//! The engine knows nothing about windows, GPUs or JavaScript; those layers sit above it.

mod anchor;
mod scrollfx;
mod viewtx;
mod assets;
mod boxtree;
mod table;
mod edit;
pub mod motion;
mod paint;
mod style;

pub use assets::{AssetProvider, DirAssets, ImageEntry, MapAssets};
pub use edit::{EditOp, EditResult};
pub use paint::{HitEntry, ScrollInfo};
pub use motion::Motion;

use assets::Images;
use rendrix_css::animation::mat_apply;
use rendrix_css::{Color, ComputedStyle, Cursor, RuleSet};
use rendrix_dom::{Document, NodeId};
use rendrix_gfx::{DisplayList, TextSystem};
use rendrix_layout::{InlineContent, LayoutEngine, LayoutNode, LayoutResult, TaffyEngine, TextMeasurer};
use std::cell::{Ref, RefCell, RefMut};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Side of the square grip at the bottom-right corner of a `resize`-able element, in CSS px.
pub const RESIZE_GRIP: f32 = 14.0;

/// Collect the inline content of every text block in a box tree (deduplicated by the
/// caller's text system, which keys by `InlineContent::key`). Used by the first-frame
/// prewarm so the text system can shape before Taffy asks.
fn collect_inline_texts(n: &LayoutNode, out: &mut Vec<Arc<InlineContent>>) {
    if let rendrix_layout::LayoutKind::Text(c) = &n.kind {
        out.push(c.clone());
    }
    for c in &n.children {
        collect_inline_texts(c, out);
    }
}

/// Adapter so layout can measure text through the engine's shared text system.
struct Measurer<'a>(&'a RefCell<TextSystem>);

impl TextMeasurer for Measurer<'_> {
    fn measure(&mut self, content: &InlineContent, max_width: Option<f32>) -> (f32, f32) {
        self.0.borrow_mut().measure(content, max_width)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct UpdateInfo {
    /// A new display list was produced.
    pub repainted: bool,
    /// Transitions or animations are running: call `update` again next frame.
    pub animating: bool,
    /// Absolute time (engine seconds) at which something time-driven (caret blink) needs a frame.
    pub next_wake: Option<f64>,
}

#[derive(Debug, Default, Clone)]
pub struct EngineStats {
    pub frames: u64,
    pub restyles: u64,
    pub layouts: u64,
    pub full_restyles: u64,
    /// Elements and generated boxes whose style was worked out, and those that reused the result
    /// of an equal one in the same restyle.
    pub style_computed: u64,
    pub style_shared: u64,
    pub last_layout_micros: u64,
    pub last_style_micros: u64,
    pub last_paint_micros: u64,
    /// Fine-grained sub-phases of the most recent update. `last_layout_micros` remains the
    /// combined box-build + Taffy time; these split it without changing that public value.
    pub last_box_build_micros: u64,
    pub last_taffy_layout_micros: u64,
    /// The Taffy layout column split three ways: box→Taffy sync, Taffy's own solve, and the
    /// geometry collect. They sum to `last_taffy_layout_micros` (minus bookkeeping).
    pub last_taffy_sync_micros: u64,
    pub last_taffy_solve_micros: u64,
    pub last_taffy_collect_micros: u64,
    /// Nanoseconds (converted to micros) spent shaping text during the most recent update,
    /// snapshotted from `TextSystem::shape_nanos`. Includes layout measurement and display-list
    /// painting (both call `TextSystem::paragraph`); excludes renderer glyph rasterisation / GPU.
    pub last_text_shape_micros: u64,
    /// Micros spent in the first-frame parallel text prewarm (between box build and Taffy
    /// layout; zero on later frames and when the prewarm skips). Counted separately so the
    /// box-build and Taffy rows stay attributable.
    pub last_prewarm_micros: u64,
    /// First repainted update of the session, latched before `frames` increments so a second
    /// `update` in the same frame cannot overwrite it. Zero until that phase actually runs.
    pub first_style_micros: u64,
    pub first_box_build_micros: u64,
    pub first_taffy_layout_micros: u64,
    pub first_text_shape_micros: u64,
    pub first_prewarm_micros: u64,
    pub first_paint_micros: u64,
    /// M0 shaping signals (populated per frame; Taffy new/restyled node counts
    /// stay inside `TaffyEngine` until its layout API exposes them).
    pub shape_count: usize,
    pub cache_hits: usize,
    pub cache_len: usize,
}

/// A constraint-validation message bubble, anchored to the control that failed.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationBubble {
    pub node: NodeId,
    pub message: String,
}

/// One decoded picture on its way to the GPU, tagged with the element that shows it.
pub struct VideoFrameUpload {
    pub node: NodeId,
    pub width: u32,
    pub height: u32,
    /// Interleaved RGBA8, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

pub struct Engine {
    pub doc: Document,
    pub canvases: rendrix_gfx::canvas::CanvasStore,
    /// The device this engine's output is drawn with, once the platform has one. Accelerated
    /// canvases and the WebGPU API share it.
    pub gpu: Option<rendrix_gfx::GpuContext>,
    /// Application shaders by the element they are applied to.
    effects: HashMap<NodeId, Arc<rendrix_gfx::effects::Effect>>,
    /// The last paint showed an animated effect, so another frame is due.
    effect_running: std::cell::Cell<bool>,
    pub canvas_scenes: HashMap<NodeId, rendrix_gfx::canvas_scene::CanvasScene>,
    retired_images: RefCell<Vec<rendrix_gfx::ImageId>>,
    pub(crate) text: RefCell<TextSystem>,
    /// The constraint-validation bubble shown for a failed `reportValidity()` / submit, if any.
    validation_bubble: Option<ValidationBubble>,
    layout: TaffyEngine,
    pub(crate) assets: Box<dyn AssetProvider>,
    pub(crate) images: RefCell<Images>,
    /// Bytes of decoded pictures handed to the renderer per frame, so a page full of them does not
    /// spend one long frame on copies. Unlimited by default.
    pub upload_budget: usize,
    uploads_left: std::cell::Cell<bool>,
    /// Current picture size per `<video>` node (what layout treats as its intrinsic size).
    pub(crate) video_frames: RefCell<HashMap<NodeId, (u32, u32)>>,
    /// Pictures waiting for the renderer to upload them under `video_image_id(node)`.
    video_uploads: RefCell<Vec<VideoFrameUpload>>,
    pub viewport: (f32, f32),
    pub scale: f32,
    pub dark: bool,
    /// The user's "reduce motion" preference, what `@media (prefers-reduced-motion: reduce)`
    /// matches against. The platform owns the real value (an OS setting, or the browser's).
    pub reduced_motion: bool,
    /// Safe-area insets (top, right, bottom, left) in CSS px, exposed as `env(safe-area-inset-*)`.
    pub safe_area: [f32; 4],
    /// On-screen keyboard height in CSS px, exposed as `env(keyboard-inset-height)`.
    pub keyboard_h: f32,

    /// Threads one frame of this engine may use, this one included. 1 keeps everything on the
    /// calling thread; the result is the same for every value.
    pub threads: usize,

    pub(crate) rules: RuleSet,
    pub(crate) rules_dirty: bool,
    pub(crate) rules_media_sig: Option<(u32, u32, u32, bool, bool)>,
    pub(crate) adopted_sheets: Vec<String>,
    pub(crate) loaded_fonts: HashSet<String>,
    pub(crate) styles: Vec<Option<Arc<ComputedStyle>>>,
    pub(crate) pseudo: HashMap<(NodeId, bool), Arc<ComputedStyle>>,
    pub(crate) anim: HashMap<NodeId, style::AnimState>,
    pub now: f64,

    /// P1: the previous frame's box tree persists across `update` calls so dirty regions can
    /// be rebuilt and spliced by NodeId instead of rebuilding the whole tree.
    pub(crate) layout_tree: Option<LayoutNode>,
    layout_result: LayoutResult,
    /// Container sizes from the last layout, used to evaluate `@container` during restyle.
    pub(crate) container_sizes: Arc<HashMap<u64, rendrix_css::ContainerInfo>>,
    /// Never changed once painted, so other threads can keep drawing it while the next one is made.
    display: Arc<DisplayList>,
    /// Note motion a presenter may advance on its own (see [`motion`]). Off by default.
    pub record_motion: bool,
    motions: Vec<motion::Motion>,
    hits: Vec<HitEntry>,
    scrolls: Vec<ScrollInfo>,
    rects: HashMap<NodeId, [f32; 4]>,
    scroll: RefCell<HashMap<NodeId, (f32, f32)>>,
    /// Smooth scrolls in flight: (from, to, start time).
    scroll_anim: HashMap<NodeId, ((f32, f32), (f32, f32), f64)>,
    /// Snap containers a user scroll moved, with the time of the last input.
    snap_pending: HashMap<NodeId, f64>,
    /// The captured or running view transition.
    view_transition: Option<viewtx::ViewTransition>,
    vt_counter: u32,
    /// Named elements of the last paint, for capturing a view transition.
    vt_ranges: Vec<viewtx::NamedRange>,
    /// The last full box-tree build met CSS counters (incremental patches are then unsafe).
    pub(crate) counters_seen: std::cell::Cell<bool>,
    input_scroll: RefCell<HashMap<NodeId, f32>>,
    caret_epoch: f64,
    last_caret_visible: bool,
    viewport_changed: bool,
    force_repaint: bool,
    pub(crate) style_changed: bool,
    /// True when the last `restyle` changed a layout-affecting property (or added
    /// a box). Paint-only restyles leave this false so `update` can skip Taffy.
    pub(crate) style_layout_changed: bool,
    /// Live computed styles that carry a `float`/`clear` or a `calc()` dimension, counted as
    /// styles are written (`restyle`) and retired (`take_freed`). Both post-passes below are
    /// whole-tree walks that cannot change anything when the count is zero — the common case
    /// for an app with no floats and no `calc()` — so they are skipped instead of walking
    /// every box on every layout.
    pub(crate) style_floats: usize,
    pub(crate) style_calcs: usize,
    last_gc: f64,
    freed_log: Vec<NodeId>,
    pub stats: EngineStats,
    /// Undo/redo stacks per text control: (value, selection_start, selection_end).
    /// Capped at 50 entries; cleared when the node is freed.
    pub(crate) undo: std::collections::HashMap<rendrix_dom::NodeId, Vec<(String, usize, usize)>>,
    pub(crate) redo: std::collections::HashMap<rendrix_dom::NodeId, Vec<(String, usize, usize)>>,
}

impl Engine {
    /// Book-keeping for [`Engine::style_floats`] / [`Engine::style_calcs`]: add a live style.
    pub(crate) fn count_style_features(&mut self, s: &Arc<ComputedStyle>) {
        if s.float != rendrix_css::Float::None || s.clear != rendrix_css::Clear::None {
            self.style_floats += 1;
        }
        if rendrix_layout::has_calc_in_style(s) {
            self.style_calcs += 1;
        }
    }

    /// Retire a style that is being replaced or dropped (its counters were added on write).
    pub(crate) fn retire_style_features(&mut self, s: Option<&ComputedStyle>) {
        let Some(s) = s else { return };
        if s.float != rendrix_css::Float::None || s.clear != rendrix_css::Clear::None {
            self.style_floats = self.style_floats.saturating_sub(1);
        }
        if rendrix_layout::has_calc_in_style(s) {
            self.style_calcs = self.style_calcs.saturating_sub(1);
        }
    }

    /// The float/clear post-pass only re-arranges containers whose children float or clear;
    /// with no floating or clearing style anywhere it provably changes nothing.
    pub(crate) fn has_float_or_clear(&self) -> bool {
        self.style_floats > 0
    }

    /// True when some computed style still carries a `calc()` dimension, which is the only
    /// thing a second exact layout pass is needed for.
    pub(crate) fn has_calc_styles(&self) -> bool {
        self.style_calcs > 0
    }

    pub fn new(assets: Box<dyn AssetProvider>) -> Engine {
        Engine::with_document(Document::new(), assets)
    }

    pub fn with_document(doc: Document, assets: Box<dyn AssetProvider>) -> Engine {
        Engine {
            doc,
            canvases: Default::default(),
            gpu: None,
            effects: HashMap::new(),
            effect_running: Default::default(),
            canvas_scenes: HashMap::new(),
            retired_images: RefCell::default(),
            text: RefCell::new(TextSystem::new()),
            validation_bubble: None,
            layout: TaffyEngine::new(),
            assets,
            images: RefCell::new(Images::default()),
            upload_budget: usize::MAX,
            uploads_left: Default::default(),
            video_frames: RefCell::new(HashMap::new()),
            video_uploads: RefCell::new(Vec::new()),
            viewport: (800.0, 600.0),
            scale: 1.0,
            dark: false,
            reduced_motion: false,
            safe_area: [0.0; 4],
            keyboard_h: 0.0,
            threads: rendrix_sched::default_threads(),
            rules: RuleSet::new(),
            rules_dirty: true,
            rules_media_sig: None,
            adopted_sheets: Vec::new(),
            loaded_fonts: HashSet::new(),
            styles: Vec::new(),
            pseudo: HashMap::new(),
            anim: HashMap::new(),
            now: 0.0,
            layout_tree: None,
            layout_result: LayoutResult::default(),
            container_sizes: Arc::new(HashMap::new()),
            display: Arc::new(DisplayList::new(800.0, 600.0, Color::WHITE)),
            record_motion: false,
            motions: Vec::new(),
            hits: Vec::new(),
            scrolls: Vec::new(),
            rects: HashMap::new(),
            scroll: RefCell::new(HashMap::new()),
            scroll_anim: HashMap::new(),
            snap_pending: HashMap::new(),
            view_transition: None,
            vt_counter: 0,
            vt_ranges: Vec::new(),
            counters_seen: std::cell::Cell::new(false),
            input_scroll: RefCell::new(HashMap::new()),
            caret_epoch: 0.0,
            last_caret_visible: false,
            viewport_changed: true,
            force_repaint: true,
            style_changed: false,
            style_layout_changed: false,
            style_floats: 0,
            style_calcs: 0,
            last_gc: 0.0,
            freed_log: Vec::new(),
            stats: EngineStats::default(),
            undo: std::collections::HashMap::new(),
            redo: std::collections::HashMap::new(),
        }
    }

    pub fn set_viewport(&mut self, width: f32, height: f32, scale: f32) {
        if (width, height, scale) != (self.viewport.0, self.viewport.1, self.scale) {
            self.viewport = (width, height);
            self.scale = scale;
            self.viewport_changed = true;
        }
    }

    /// Safe-area insets in CSS px: `[top, right, bottom, left]`.
    pub fn set_safe_area(&mut self, insets: [f32; 4]) {
        if insets != self.safe_area {
            self.safe_area = insets;
            self.viewport_changed = true;
        }
    }

    /// On-screen keyboard height in CSS px (0 when hidden).
    pub fn set_keyboard_inset(&mut self, height: f32) {
        if height != self.keyboard_h {
            self.keyboard_h = height;
            self.viewport_changed = true;
        }
    }

    pub fn set_dark(&mut self, dark: bool) {
        if self.dark != dark {
            self.dark = dark;
            self.rules_dirty = true;
        }
    }

    /// The user's reduced-motion preference: re-filters rules so `@media (prefers-reduced-motion)`
    /// blocks follow it.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        if self.reduced_motion != reduced {
            self.reduced_motion = reduced;
            self.rules_dirty = true;
        }
    }

    /// Add a constructed stylesheet (from `adoptedStyleSheets`/framework injection).
    pub fn add_stylesheet(&mut self, css: &str) {
        self.adopted_sheets.push(css.to_string());
        self.rules_dirty = true;
    }

    pub fn text_borrow(&self) -> RefMut<'_, TextSystem> {
        self.text.borrow_mut()
    }

    pub fn text_system(&self) -> Ref<'_, TextSystem> {
        self.text.borrow()
    }

    pub fn load_font(&self, data: Vec<u8>) {
        self.text.borrow_mut().load_font(data);
    }

    /// A picture and its size. Its pixels may still be on their way, see
    /// [`Engine::decode_images_in_background`].
    pub fn image_entry(&self, url: &str) -> Option<ImageEntry> {
        self.images.borrow_mut().get(url, self.assets.as_ref())
    }

    /// A picture together with its pixels, waiting for them if necessary.
    pub fn image_pixels(&self, url: &str) -> Option<ImageEntry> {
        self.images.borrow_mut().get_pixels(url, self.assets.as_ref())
    }

    /// Decode large pictures on worker threads. They take part in layout at once, from the size in
    /// their header, and appear in the first frame after their pixels arrive. Off by default: a
    /// driver that draws a single frame wants everything in it.
    pub fn decode_images_in_background(&mut self) {
        self.images.get_mut().decode_in_background();
    }

    /// Pictures being decoded on worker threads.
    pub fn images_decoding(&self) -> usize {
        self.images.borrow().decoding()
    }

    /// Rasterized inline `<svg>` for `node` at `w`×`h` px (cached by markup + size).
    pub fn inline_svg_entry(&self, node: NodeId, html: &str, w: u32, h: u32) -> Option<ImageEntry> {
        let mut images = self.images.borrow_mut();
        let old = images.svg_id(node);
        let image = images.svg(node, html, w, h)?;
        if let Some(id) = old.filter(|id| *id != image.id) {
            images.pending_upload.retain(|up| up.id != id);
            self.retired_images.borrow_mut().push(id);
        }
        Some(image)
    }

    /// Ids of nodes freed since the last call (so script-side state keyed by id can be dropped).
    pub fn take_freed_for_js(&mut self) -> Vec<NodeId> {
        self.retire_freed();
        std::mem::take(&mut self.freed_log)
    }

    /// Images decoded since the last call; the renderer must upload them under their ids. At most
    /// [`Engine::upload_budget`] bytes come at once; the rest asks for another frame.
    pub fn take_image_uploads(&self) -> Vec<ImageEntry> {
        let mut images = self.images.borrow_mut();
        let out = images.take_uploads(self.upload_budget);
        self.uploads_left.set(!images.pending_upload.is_empty());
        out
    }

    /// Show a decoded video picture for `node`. The picture is queued for upload under
    /// `rendrix_gfx::video_image_id(node)`, so a stream overwrites one texture instead of
    /// allocating one per frame. The first picture of a node also marks layout dirty (its
    /// intrinsic size just became known); later ones are paint-only, so a playing video never
    /// re-solves layout.
    pub fn set_video_frame(&mut self, node: NodeId, width: u32, height: u32, rgba: Vec<u8>) {
        if width == 0 || height == 0 || rgba.len() < (width as usize * height as usize * 4) {
            return;
        }
        let first = self.video_frames.borrow_mut().insert(node, (width, height)).is_none();
        self.video_uploads.borrow_mut().push(VideoFrameUpload { node, width, height, rgba });
        if first {
            // The intrinsic size lives outside ComputedStyle (like a replaced element's
            // width/height attribute), so the box has to be rebuilt once and layout re-solved.
            // Later frames keep that size unchanged and are paint-only.
            self.doc.dirty.content = true;
            self.doc.mark_style_dirty(node);
        }
        self.doc.dirty.paint = true;
    }

    /// The picture size a `<video>` node currently shows, once it has one.
    pub fn video_size(&self, node: NodeId) -> Option<(u32, u32)> {
        self.video_frames.borrow().get(&node).copied()
    }

    /// Pictures queued since the last call; the renderer uploads each under its node's id.
    pub fn take_video_uploads(&self) -> Vec<VideoFrameUpload> {
        std::mem::take(&mut self.video_uploads.borrow_mut())
    }

    /// Stop showing pictures for a node (its element was released or unloaded).
    pub fn clear_video_frame(&mut self, node: NodeId) {
        if self.video_frames.borrow_mut().remove(&node).is_some() {
            self.video_uploads.borrow_mut().retain(|frame| frame.node != node);
            self.retired_images.borrow_mut().push(rendrix_gfx::video_image_id(node));
            self.doc.dirty.paint = true;
        }
    }

    pub fn scenes_mut(&mut self) -> &mut rendrix_gfx::SceneStore {
        Arc::make_mut(&mut self.display).scenes_mut()
    }

    pub fn remove_scene(&mut self, node: NodeId) {
        self.canvas_scenes.remove(&node);
        if self.display.scenes.is_some() && self.scenes_mut().remove(node as u64) {
            self.doc.dirty.paint = true;
        }
    }

    /// Both JS and the frame driver can collect nodes. Retire GPU ids only
    /// when a resource existed, even if both paths observe the same free.
    fn retire_freed(&mut self) {
        // Nodes freed by the DOM must not leave stale caches behind.
        for id in self.doc.take_freed() {
            self.release_node_resources(id);
            self.freed_log.push(id);
            if let Some(slot) = self.styles.get_mut(id as usize) {
                if let Some(prev) = slot.take() {
                    self.retire_style_features(Some(&prev));
                }
            }
            self.anim.remove(&id);
            if let Some(prev) = self.pseudo.remove(&(id, true)) {
                self.retire_style_features(Some(&prev));
            }
            if let Some(prev) = self.pseudo.remove(&(id, false)) {
                self.retire_style_features(Some(&prev));
            }
            self.scroll.borrow_mut().remove(&id);
        }
    }

    /// Draw `node` through `effect`, or plainly again.
    pub fn set_effect(&mut self, node: NodeId, effect: Option<Arc<rendrix_gfx::effects::Effect>>) {
        match effect {
            Some(e) => self.effects.insert(node, e),
            None => self.effects.remove(&node),
        };
        self.doc.dirty.paint = true;
    }

    pub fn effect(&self, node: NodeId) -> Option<&Arc<rendrix_gfx::effects::Effect>> {
        self.effects.get(&node)
    }

    /// Forget every effect: the device they were made with is gone.
    pub fn clear_effects(&mut self) {
        self.effects.clear();
        self.doc.dirty.paint = true;
    }

    /// Queue every decoded picture again, for a renderer that has none of them.
    pub fn restage_images(&mut self) {
        self.images.get_mut().restage();
        self.doc.dirty.paint = true;
    }

    fn release_node_resources(&mut self, node: NodeId) {
        self.effects.remove(&node);
        self.remove_scene(node);
        if let Some(id) = self.images.get_mut().remove_svg(node) {
            self.retired_images.get_mut().push(id);
        }
        if self.canvases.remove(node) {
            self.retired_images.borrow_mut().push(rendrix_gfx::canvas_image_id(node));
        }
        self.clear_video_frame(node);
    }

    pub fn take_retired_images(&self) -> Vec<rendrix_gfx::ImageId> {
        std::mem::take(&mut self.retired_images.borrow_mut())
    }

    pub fn read_asset(&self, path: &str) -> Option<Vec<u8>> {
        self.assets.read(path)
    }

    pub fn display_list(&self) -> &DisplayList {
        &self.display
    }

    /// The last painted frame, to be drawn elsewhere.
    pub fn display_snapshot(&self) -> Arc<DisplayList> {
        self.display.clone()
    }

    /// Motion in the last painted frame (see [`Engine::record_motion`]). It refers to items of
    /// that frame's display list.
    pub fn take_motions(&mut self) -> Vec<motion::Motion> {
        std::mem::take(&mut self.motions)
    }

    /// Whether drawing the last frame reads something scripts can change without a repaint: canvas
    /// textures and effect uniforms. Such a frame has to be drawn before they run again.
    pub fn draws_live_resources(&self) -> bool {
        self.doc.has_canvas || !self.effects.is_empty()
    }

    pub fn caret_geometry(&self, content: &InlineContent, width: Option<f32>, byte: usize) -> (f32, f32, f32) {
        self.text.borrow_mut().caret(content, width, byte)
    }

    pub fn input_scroll(&self, id: NodeId, caret_x: f32, width: f32) -> f32 {
        let mut m = self.input_scroll.borrow_mut();
        let cur = m.entry(id).or_insert(0.0);
        if caret_x - *cur > width - 2.0 {
            *cur = caret_x - (width - 2.0);
        }
        if caret_x < *cur {
            *cur = caret_x;
        }
        *cur = cur.max(0.0);
        *cur
    }

    pub fn scroll_offset(&self, id: NodeId, max_x: f32, max_y: f32) -> (f32, f32) {
        let m = self.scroll.borrow();
        let (x, y) = m.get(&id).copied().unwrap_or((0.0, 0.0));
        (x.clamp(0.0, max_x), y.clamp(0.0, max_y))
    }

    pub fn set_scroll(&mut self, id: NodeId, x: f32, y: f32) {
        self.scroll_anim.remove(&id);
        self.scroll.borrow_mut().insert(id, (x.max(0.0), y.max(0.0)));
        self.force_repaint = true;
    }

    /// Duration of a smooth scroll, in seconds.
    const SMOOTH_SCROLL: f64 = 0.3;

    /// Scroll `id` to (x, y) with an eased animation (`behavior: 'smooth'`).
    pub fn smooth_scroll_to(&mut self, id: NodeId, x: f32, y: f32) {
        let from = self.get_scroll(id);
        let max = self.scrolls.iter().find(|s| s.node == id).map(|s| (s.max_x, s.max_y)).unwrap_or((0.0, 0.0));
        let to = (x.clamp(0.0, max.0), y.clamp(0.0, max.1));
        if from == to {
            self.scroll_anim.remove(&id);
            return;
        }
        self.scroll.borrow_mut().insert(id, from);
        self.scroll_anim.insert(id, (from, to, self.now));
        self.force_repaint = true;
    }

    /// Where `id` is headed: the end of a running smooth scroll, else its current offset.
    pub fn scroll_target(&self, id: NodeId) -> (f32, f32) {
        self.scroll_anim.get(&id).map(|a| a.1).unwrap_or_else(|| self.get_scroll(id))
    }

    /// True when `scroll-behavior: smooth` applies to programmatic scrolls of `id`.
    pub fn prefers_smooth_scroll(&self, id: NodeId) -> bool {
        self.style_of(id).is_some_and(|s| s.scroll_behavior == rendrix_css::ScrollBehavior::Smooth)
    }

    /// Advances smooth scrolls; true while any is still running.
    fn tick_scroll(&mut self, now: f64) -> bool {
        if self.scroll_anim.is_empty() {
            return false;
        }
        let mut done = Vec::new();
        for (id, (from, to, start)) in &self.scroll_anim {
            let t = ((now - start) / Self::SMOOTH_SCROLL).clamp(0.0, 1.0) as f32;
            // Ease-in-out cubic.
            let e = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
            self.scroll.borrow_mut().insert(*id, (from.0 + (to.0 - from.0) * e, from.1 + (to.1 - from.1) * e));
            if t >= 1.0 {
                done.push(*id);
            }
        }
        for id in done {
            self.scroll_anim.remove(&id);
        }
        self.force_repaint = true;
        !self.scroll_anim.is_empty()
    }

    pub fn get_scroll(&self, id: NodeId) -> (f32, f32) {
        let m = self.scroll.borrow().get(&id).copied().unwrap_or((0.0, 0.0));
        let max = self.scrolls.iter().find(|s| s.node == id).map(|s| (s.max_x, s.max_y)).unwrap_or((0.0, 0.0));
        (m.0.clamp(0.0, max.0), m.1.clamp(0.0, max.1))
    }

    /// Scroll extents (scrollWidth, scrollHeight, clientWidth, clientHeight) of an element.
    pub fn scroll_metrics(&self, id: NodeId) -> Option<(f32, f32, f32, f32)> {
        let b = self.layout_result.boxes.get(&(id as u64))?;
        let cw = b.width - b.border[1] - b.border[3];
        let ch = b.height - b.border[0] - b.border[2];
        Some((b.content_width.max(cw), b.content_height.max(ch), cw, ch))
    }

    // ------------------------------------------------------------------------------------
    // The pipeline
    // ------------------------------------------------------------------------------------

    pub fn caret_visible(&self) -> bool {
        ((self.now - self.caret_epoch) * 2.0).floor() as i64 % 2 == 0
    }

    /// Restart caret blinking (call on any editing or focus change).
    pub fn reset_caret(&mut self) {
        self.caret_epoch = self.now;
        self.force_repaint = true;
    }

    fn focused_text_control(&self) -> Option<NodeId> {
        self.doc.focused().filter(|n| self.doc.is_text_control(*n))
    }

    /// DOM, stylesheet or viewport changes waiting to be applied (ignores running animations, which
    /// advance by themselves each frame).
    pub fn has_pending_changes(&self) -> bool {
        let d = &self.doc.dirty;
        d.all_style || d.layout || d.paint || !d.style_roots.is_empty() || !d.state_roots.is_empty() || self.doc.sheets_dirty || self.rules_dirty || self.viewport_changed || self.force_repaint
    }

    /// Does the document need a new frame? Cheap check used by the frame scheduler.
    pub fn needs_update(&self) -> bool {
        let d = &self.doc.dirty;
        d.all_style || d.layout || d.paint || !d.style_roots.is_empty() || !d.state_roots.is_empty() || self.doc.sheets_dirty || self.rules_dirty || self.viewport_changed || self.force_repaint || self.motion_running() || self.effect_running.get() || self.uploads_left.get() || self.images.borrow().has_arrivals()
    }

    /// Bring styles, layout and paint up to date. When layout changes the size of a query
    /// container, the tree is restyled and laid out again before painting.
    pub fn update(&mut self, now: f64) -> UpdateInfo {
        // Each pass settles at least one more level of nested containers. A style that keeps
        // flipping its own container's size is painted as is and revisited next frame.
        const PASSES: usize = 8;
        for pass in 1..PASSES {
            if let Some(info) = self.update_pass(now, pass < PASSES - 1) {
                return info;
            }
        }
        self.update_pass(now, false).expect("the last pass always paints")
    }

    /// One style/layout/paint pass. Returns `None`, without painting, when `may_defer` is set
    /// and the layout changed a container size.
    fn update_pass(&mut self, now: f64, may_defer: bool) -> Option<UpdateInfo> {
        self.now = now;
        self.stats.last_style_micros = 0;
        self.stats.last_layout_micros = 0;
        self.stats.last_paint_micros = 0;
        self.stats.last_box_build_micros = 0;
        self.stats.last_taffy_layout_micros = 0;
        self.stats.last_taffy_sync_micros = 0;
        self.stats.last_taffy_solve_micros = 0;
        self.stats.last_taffy_collect_micros = 0;
        self.stats.last_text_shape_micros = 0;
        self.stats.last_prewarm_micros = 0;
        // Latch the first repainted update. A second `update` inside the same `Session::frame`
        // sees `frames >= 1` and leaves the first-frame snapshot alone.
        let is_first = self.stats.frames == 0;
        let shape_nanos_start = self.text.borrow().shape_nanos;
        // Fresh per-frame: `restyle` sets this when a layout-affecting style changes;
        // when restyle is skipped it must read false (not the previous frame's value).
        self.style_layout_changed = false;
        let t0 = web_time::Instant::now();
        let arrived = self.images.get_mut().collect();
        self.doc.dirty.paint |= arrived.decoded > 0 || self.uploads_left.take();
        if arrived.broken > 0 {
            // Boxes were sized for a picture that does not exist.
            self.doc.mark_all_style_dirty();
        }
        let sheets_were_dirty = self.doc.sheets_dirty || self.rules_dirty;
        let rules_rebuilt = self.refresh_rules();
        // Sweep detached, unreferenced subtrees at most once a second.
        if now - self.last_gc >= 1.0 {
            self.last_gc = now;
            self.doc.collect_garbage();
        }
        self.retire_freed();
        let dirty = self.doc.take_dirty();
        // Subtrees that were detached lose their cached styles: re-attaching restyles them in context.
        for root in &dirty.detached {
            for n in self.doc.depth_first(*root) {
                if let Some(slot) = self.styles.get_mut(n as usize) {
                    if let Some(prev) = slot.take() {
                        self.retire_style_features(Some(&prev));
                    }
                }
                self.anim.remove(&n);
                if let Some(prev) = self.pseudo.remove(&(n, true)) {
                    self.retire_style_features(Some(&prev));
                }
                if let Some(prev) = self.pseudo.remove(&(n, false)) {
                    self.retire_style_features(Some(&prev));
                }
            }
        }
        // P3 phase-1: a rebuild caused only by the media-context change (resize, DPR, dark
        // mode) with no `@media` rules, no viewport-relative declarations and no inline
        // viewport styles provably changes no computed style: percentages resolve at layout
        // time, never in the cascade. Skip the restyle; layout still reruns below.
        let viewport_neutral = !self.rules.has_media_rules
            && !self.rules.has_container_rules
            && !self.rules.uses_viewport_units
            && !self.doc.inline_viewport_units;
        let media_only_rebuild = rules_rebuilt && !sheets_were_dirty && !dirty.all_style;
        let mut all = dirty.all_style || rules_rebuilt || self.viewport_changed;
        if media_only_rebuild && self.viewport_changed && viewport_neutral {
            all = dirty.all_style;
        }
        let mut restyled = false;
        if all || !dirty.style_roots.is_empty() || !dirty.state_roots.is_empty() {
            restyled = self.restyle(all, dirty.style_roots.clone(), dirty.state_roots.clone());
            self.stats.restyles += 1;
            if all {
                self.stats.full_restyles += 1;
            }
        }
        self.stats.last_style_micros = t0.elapsed().as_micros() as u64;
        let snapping = self.tick_snap(now);
        let transitioning = self.tick_view_transition(now);
        let scrolling = self.tick_scroll(now) || snapping || transitioning;
        let (ended, ended_layout) = self.tick_motion(now);
        let animating = self.motion_running() || scrolling || self.effect_running.get();

        // Caret blink toggles need a repaint without any DOM change.
        let caret_state = self.focused_text_control().is_some() && self.caret_visible();
        let caret_toggled = self.focused_text_control().is_some() && caret_state != self.last_caret_visible;
        self.last_caret_visible = caret_state;

        let needs = !ended.is_empty() || restyled || dirty.layout || dirty.paint || self.viewport_changed || self.layout_tree.is_none() || animating || caret_toggled || self.force_repaint;
        if !needs {
            return Some(UpdateInfo { repainted: false, animating: false, next_wake: self.next_wake() });
        }
        // Paint-only fast path: when no box geometry can have changed, rebuild boxes
        // for fresh (effective) styles but reuse the last Taffy solution. This skips
        // the ~5 ms full-tree Taffy re-solve on 9k nodes for e.g. background-color
        // toggles and opacity/transform transitions.
        let anim_layout = ended_layout || self.anim_needs_layout();
        // A sampled width can mix px and % even when neither base style contains calc().
        let calc_hint = if anim_layout { None } else { Some(self.has_calc_styles()) };
        let layout_needed = self.viewport_changed
            || dirty.structure
            || dirty.content
            || self.style_layout_changed
            || anim_layout
            || self.layout_tree.is_none()
            || !dirty.detached.is_empty();
        let vp_changed = self.viewport_changed;
        self.viewport_changed = false;
        self.force_repaint = false;

        if !layout_needed {
            let t1 = web_time::Instant::now();
            let mut refreshed = false;
            // Paint-only: geometry is unchanged, so reuse the Taffy solution. Patch the
            // dirty box units instead of rebuilding the whole tree — a class/text toggle
            // now touches one subtree rather than all ~9k boxes.
            if let Some(mut tree) = self.layout_tree.take() {
                // Animating nodes must also be patched: their *effective* style changes
                // every frame (sampled transition/animation), even though no DOM mutation
                // marked them. Rebuilding just their units keeps a running transition on
                // the incremental path instead of forcing a full tree rebuild per frame.
                let mut roots: Vec<NodeId> = dirty
                    .style_roots
                    .iter()
                    .chain(dirty.state_roots.iter())
                    .copied()
                    .chain(self.anim_paint_ids())
                    .chain(ended.iter().copied())
                    .collect();
                roots.retain(|n| self.doc.is_alive(*n) && self.doc.is_connected(*n));
                if !all && roots.is_empty() {
                    // No box input changed (e.g. caret blink, static fill): reuse as-is.
                    self.layout_tree = Some(tree);
                    refreshed = true;
                } else if !all && boxtree::patch_tree(self, &mut tree, &roots) {
                    // Only the dirty units were rebuilt; the old Taffy solution is still
                    // valid because no geometry-affecting property changed.
                    self.layout_tree = Some(tree);
                    refreshed = true;
                } else if let Some(mut fresh) = boxtree::Builder::new(self).build_root() {
                    let mut s = (*fresh.style).clone();
                    s.width = rendrix_css::Dim::Px(self.viewport.0);
                    fresh.style = Arc::new(s);
                    self.layout_tree = Some(fresh);
                    refreshed = true;
                } else {
                    // No root box (e.g. root display:none): keep None, paint handles it.
                    refreshed = true;
                }
                // `layout_result` (old Taffy solution) is kept in every branch above.
            } else if boxtree::Builder::new(self).build_root().is_some() {
                // layout_tree was None but layout_needed false should not happen;
                // fall through to full layout below for safety.
            }
            // Paint-only path: the box work above is the whole geometry phase (no Taffy re-solve).
            self.stats.last_box_build_micros = t1.elapsed().as_micros() as u64;
            if refreshed {
                // No Taffy run: geometry is provably unchanged.
                self.stats.last_layout_micros = t1.elapsed().as_micros() as u64;
                let t2 = web_time::Instant::now();
                self.paint();
                self.stats.last_paint_micros = t2.elapsed().as_micros() as u64;
                {
                    let text = self.text.borrow();
                    self.stats.shape_count = text.shape_count;
                    self.stats.cache_hits = text.cache_hits;
                    self.stats.cache_len = text.cache_len();
                }
                self.finalize_frame_stats(shape_nanos_start, is_first);
                self.stats.frames += 1;
                return Some(UpdateInfo { repainted: true, animating, next_wake: self.next_wake() });
            }
            // Fall through to the full layout path (correctness first).
        }

        // Full layout path (geometry may have changed).
        {
            let t1 = web_time::Instant::now();
            // P1: incremental box generation. The previous frame's tree persists in
            // `layout_tree`; dirty regions are rebuilt and spliced by NodeId while clean
            // style-identical subtrees are reused. Falls back to `build_root` whenever the
            // patch cannot preserve full-build semantics (then output is still identical).
            // Animations no longer disable patching: running motion only patches the
            // animating units each frame (their effective styles change per frame), and
            // layout-affecting motion reaches Taffy through the rebuilt units' style diff.
            let mut patched = false;
            if !all {
                if let Some(mut tree) = self.layout_tree.take() {
                    let mut roots: Vec<NodeId> =
                        dirty.style_roots.iter().chain(dirty.state_roots.iter()).copied().collect();
                    roots.extend(self.anim_ids());
                    roots.extend(ended.iter().copied());
                    roots.retain(|n| self.doc.is_alive(*n) && self.doc.is_connected(*n));
                    let mut dirty_boxes: HashSet<u64> = HashSet::new();
                    if roots.is_empty() {
                        // No style-affecting change (e.g. a viewport-only resize whose
                        // restyle P3 skipped): styles — hence boxes — are identical, so the
                        // persisted tree is reused and only Taffy re-solves.
                        patched = true;
                        // No hint available: TaffyEngine falls back to a full sync.
                    } else {
                        let (ok, units) = boxtree::patch_tree_with_units(self, &mut tree, &roots);
                        patched = ok;
                        // The *box ids* of the rebuilt units — exact, even when a dirty DOM
                        // node has no box of its own (display:contents / pseudo / table parts).
                        dirty_boxes = units.into_iter().collect();
                    }
                    if patched {
                        if vp_changed {
                            boxtree::refresh_root_width(&mut tree, self.viewport.0);
                            // A viewport-only change reuses every box, so only the root's style
                            // (its width) is new. Hinting the root lets the sync skip the ~9k
                            // unchanged boxes instead of re-converting all of them; the sync's
                            // source-`Arc` check still catches any box that did change.
                            if roots.is_empty() {
                                dirty_boxes.insert(tree.id);
                            }
                        }
                        // Thread the dirty box ids into Taffy: clean subtrees skip `to_taffy`
                        // conversion, and unchanged boxes are carried forward in place rather
                        // than re-inserted into a fresh ~9000-entry map. TaffyEngine expands the
                        // hint to box-tree ancestors and guards it with the cached source Arc,
                        // so correctness never depends on the hint being complete.
                        let box_elapsed = t1.elapsed();
                        self.stats.last_box_build_micros += box_elapsed.as_micros() as u64;
                        let hint = if dirty_boxes.is_empty() { None } else { Some(&dirty_boxes) };
                        self.layout.calc_hint = calc_hint;
                        self.layout.layout_incremental_in_place(
                            &tree,
                            self.viewport,
                            &mut Measurer(&self.text),
                            &mut self.layout_result,
                            hint,
                        );
                        self.stats.last_taffy_layout_micros +=
                            t1.elapsed().saturating_sub(box_elapsed).as_micros() as u64;
                        self.stats.last_taffy_sync_micros += self.layout.last_sync_micros;
                        self.stats.last_taffy_solve_micros += self.layout.last_solve_micros;
                        self.stats.last_taffy_collect_micros += self.layout.last_collect_micros;
                        self.layout_tree = Some(tree);
                        if self.has_float_or_clear() && self.apply_float_clear() {
                            self.relayout_after_float_wrap();
                        }
                    }
                    // else: `tree` may have been partially drained into the reuse pool, so it
                    // is dropped here and the full rebuild below replaces it.
                }
            }
            if !patched {
                let tree = boxtree::Builder::new(self).build_root();
                if let Some(mut tree) = tree {
                    // The root fills the viewport width.
                    let mut s = (*tree.style).clone();
                    s.width = rendrix_css::Dim::Px(self.viewport.0);
                    tree.style = Arc::new(s);
                    let box_elapsed = t1.elapsed();
                    self.stats.last_box_build_micros += box_elapsed.as_micros() as u64;
                    // Layout measures every text block at min- and max-content, so what it needs
                    // shaped is known now. The text system shapes what is new on the worker pool
                    // when there is enough of it.
                    if self.threads > 1 {
                        let mut contents = Vec::new();
                        collect_inline_texts(&tree, &mut contents);
                        let t_prewarm = web_time::Instant::now();
                        self.text.borrow_mut().prewarm_parallel(&contents, self.threads);
                        self.stats.last_prewarm_micros = t_prewarm.elapsed().as_micros() as u64;
                    }
                    let t_taffy = web_time::Instant::now();
                    self.layout.calc_hint = calc_hint;
                    self.layout_result = self.layout.layout(&tree, self.viewport, &mut Measurer(&self.text));
                    self.stats.last_taffy_layout_micros += t_taffy.elapsed().as_micros() as u64;
                    self.stats.last_taffy_sync_micros += self.layout.last_sync_micros;
                    self.stats.last_taffy_solve_micros += self.layout.last_solve_micros;
                    self.stats.last_taffy_collect_micros += self.layout.last_collect_micros;
                    self.layout_tree = Some(tree);
                    if self.has_float_or_clear() && self.apply_float_clear() {
                        self.relayout_after_float_wrap();
                    }
                } else {
                    self.layout_tree = None;
                    self.layout_result = LayoutResult::default();
                }
            }
            self.apply_anchor_positioning();
            self.stats.layouts += 1;
            self.stats.last_layout_micros = t1.elapsed().as_micros() as u64;
        }
        // `@container` conditions and container units need geometry. Refresh the map and, when
        // a container changed size, force a rule rebuild and run another pass before painting.
        let mut containers_changed = false;
        if self.rules.has_container_rules || self.rules.uses_container_units || self.doc.inline_container_units {
            let previous = self.container_sizes.clone();
            self.refresh_container_sizes();
            if previous != self.container_sizes {
                self.rules_dirty = true;
                containers_changed = true;
                if may_defer {
                    return None;
                }
            }
        }

        let t2 = web_time::Instant::now();
        self.paint();
        self.stats.last_paint_micros = t2.elapsed().as_micros() as u64;
        {
            let text = self.text.borrow();
            self.stats.shape_count = text.shape_count;
            self.stats.cache_hits = text.cache_hits;
            self.stats.cache_len = text.cache_len();
        }
        self.finalize_frame_stats(shape_nanos_start, is_first);
        self.stats.frames += 1;
        Some(UpdateInfo { repainted: true, animating: animating || containers_changed, next_wake: self.next_wake() })
    }

    /// Convert the shaping-nanos delta into micros and, on the first repainted update, latch the
    /// startup breakdown so a second `update` in the same frame cannot overwrite it.
    fn finalize_frame_stats(&mut self, shape_nanos_start: u64, is_first: bool) {
        let shape_nanos = self.text.borrow().shape_nanos;
        self.stats.last_text_shape_micros = shape_nanos.saturating_sub(shape_nanos_start) / 1000;
        if is_first {
            self.stats.first_style_micros = self.stats.last_style_micros;
            self.stats.first_box_build_micros = self.stats.last_box_build_micros;
            self.stats.first_taffy_layout_micros = self.stats.last_taffy_layout_micros;
            self.stats.first_text_shape_micros = self.stats.last_text_shape_micros;
            self.stats.first_prewarm_micros = self.stats.last_prewarm_micros;
            self.stats.first_paint_micros = self.stats.last_paint_micros;
        }
    }

    fn next_wake(&self) -> Option<f64> {
        let caret = self.focused_text_control().is_some().then(|| {
            let phase = (self.now - self.caret_epoch) * 2.0;
            self.caret_epoch + (phase.floor() + 1.0) / 2.0
        });
        // Workers cannot wake the platform's event loop, so look again shortly.
        let decoding = (self.images_decoding() > 0).then_some(self.now + 0.008);
        [caret, self.snap_deadline(), decoding].into_iter().flatten().reduce(f64::min)
    }

    /// Viewport rects from the layout tree for boxes the painter did not reach, following
    /// scroll offsets like the painter does (transforms are not applied).
    fn add_layout_rects(&self, n: &LayoutNode, origin: (f32, f32), rects: &mut HashMap<NodeId, [f32; 4]>, is_root: bool) {
        let Some(b) = self.layout_result.boxes.get(&n.id) else { return };
        let r = [origin.0 + b.x, origin.1 + b.y, b.width, b.height];
        if n.id & boxtree::ANON == 0 {
            rects.entry(n.id as NodeId).or_insert(r);
        }
        let mut child = (r[0], r[1]);
        if n.style.clips_overflow() || is_root {
            let inner_w = b.width - b.border[1] - b.border[3];
            let inner_h = b.height - b.border[0] - b.border[2];
            let (sx, sy) = self.scroll_offset(n.id as NodeId, (b.content_width - inner_w).max(0.0), (b.content_height.max(if is_root { b.height } else { 0.0 }) - if is_root { self.viewport.1 } else { inner_h }).max(0.0));
            child = (r[0] - sx, r[1] - sy);
        }
        for c in &n.children {
            self.add_layout_rects(c, child, rects, false);
        }
    }

    fn paint(&mut self) {
        self.effect_running.set(false);
        let Some(tree) = self.layout_tree.take() else {
            let mut list = DisplayList::new(self.viewport.0, self.viewport.1, Color::WHITE);
            list.scenes = self.display.scenes.clone();
            self.display = Arc::new(list);
            self.motions.clear();
            self.hits.clear();
            return;
        };
        let html = self.doc.document_element().unwrap_or(0);
        let body = self.doc.body();
        let html_bg = self.style_of(html).map(|s| s.background_color).unwrap_or(Color::TRANSPARENT);
        // `color-scheme: dark` on the root darkens the canvas, as browsers do.
        let canvas = if self.style_of(html).is_some_and(|s| s.color_scheme.is_dark(self.dark)) { Color::from_u8(18, 18, 18, 1.0) } else { Color::WHITE };
        let (bg, skip_body) = if html_bg.a > 0.0 {
            (html_bg, None)
        } else {
            match body.and_then(|b| self.style_of(b).map(|s| (b, s.background_color))) {
                Some((b, c)) if c.a > 0.0 => (c, Some(b)),
                _ => (canvas, None),
            }
        };
        // An opaque canvas colour: composite translucent backgrounds onto the canvas.
        let bg = if bg.a < 1.0 { canvas.lerp(Color { a: 1.0, ..bg }, bg.a) } else { bg };
        let list = DisplayList::new(self.viewport.0, self.viewport.1, bg);
        let mut painter = paint::Painter::new(self, &self.layout_result, list, html);
        painter.set_skip_body_background(skip_body);
        painter.paint_root(&tree);
        if let (Some(rect), Some((_, message))) = (self.validation_bubble_rect(), self.validation_bubble()) {
            let content = self.bubble_content(message);
            painter.push_validation_bubble(rect, &content, self.bubble_colors());
        }
        let paint::Painter { mut list, hits, scrolls, vt_ranges, motions, .. } = painter;
        self.motions = motions;
        if self.view_transition.is_some() {
            // Rearranges the items the motions point at.
            self.motions.clear();
            self.paint_view_transition(&mut list, &vt_ranges);
        }
        self.vt_ranges = vt_ranges;
        let mut rects = HashMap::new();
        for h in &hits {
            rects.entry(h.node).or_insert(h.rect);
        }
        // Boxes culled from painting (outside a clip or the viewport) still have geometry.
        self.add_layout_rects(&tree, (0.0, 0.0), &mut rects, true);
        list.scenes = self.display.scenes.clone();
        self.display = Arc::new(list);
        self.hits = hits;
        self.scrolls = scrolls;
        self.rects = rects;
        self.layout_tree = Some(tree);
    }

    /// Advance the engine clock without producing a frame (so style/geometry reads from script see
    /// transitions and animations at the current time).
    pub fn set_time(&mut self, now: f64) {
        if now > self.now {
            self.now = now;
        }
    }

    /// Bring geometry up to date after DOM changes (forced synchronous layout, like `offsetWidth`).
    pub fn ensure_layout(&mut self) {
        if self.needs_update() {
            let now = self.now;
            self.update(now);
        }
    }

    // ------------------------------------------------------------------------------------
    // Geometry queries
    // ------------------------------------------------------------------------------------

    /// Border-box rectangle of an element in viewport coordinates (x, y, w, h); transforms are applied
    /// to the returned bounding box.
    pub fn element_rect(&self, id: NodeId) -> Option<[f32; 4]> {
        let r = *self.rects.get(&id)?;
        // Apply the cumulative transform recorded for hit testing, if any. Boxes culled from
        // painting (scrolled out of view) have no hit entry and keep their layout rect.
        let inv = self.hits.iter().find(|h| h.node == id).and_then(|h| h.inv);
        match inv.and_then(rendrix_css::animation::mat_invert) {
            Some(m) => {
                let cs = [mat_apply(m, r[0], r[1]), mat_apply(m, r[0] + r[2], r[1]), mat_apply(m, r[0], r[1] + r[3]), mat_apply(m, r[0] + r[2], r[1] + r[3])];
                let x0 = cs.iter().map(|c| c.0).fold(f32::MAX, f32::min);
                let x1 = cs.iter().map(|c| c.0).fold(f32::MIN, f32::max);
                let y0 = cs.iter().map(|c| c.1).fold(f32::MAX, f32::min);
                let y1 = cs.iter().map(|c| c.1).fold(f32::MIN, f32::max);
                Some([x0, y0, x1 - x0, y1 - y0])
            }
            None => Some(r),
        }
    }

    /// The value a range input takes when the pointer is at viewport point `(x, y)`
    /// (not yet snapped to the step).
    pub fn range_value_at(&self, id: NodeId, x: f32, y: f32) -> Option<f64> {
        let state = self.doc.range_state(id)?;
        let style = self.style_of(id)?;
        let rect = self.element_rect(id)?;
        let b = self.layout_result.boxes.get(&(id as u64))?;
        let content = [
            rect[0] + b.border[3] + b.padding[3],
            rect[1] + b.border[0] + b.padding[0],
            rect[2] - b.border[3] - b.padding[3] - b.border[1] - b.padding[1],
            rect[3] - b.border[0] - b.padding[0] - b.border[2] - b.padding[2],
        ];
        let axis = paint::RangeAxis::of(&style, content);
        let Some(fraction) = axis.fraction_at(if axis.vertical { y } else { x }) else { return Some(state.value) };
        Some(state.min + f64::from(fraction) * (state.max - state.min).max(0.0))
    }

    /// `(vertical, reversed)` orientation of a range input's track.
    pub fn range_orientation(&self, id: NodeId) -> (bool, bool) {
        self.style_of(id).map_or((false, false), |s| (s.writing_mode.is_vertical(), s.direction == rendrix_css::Direction::Rtl))
    }

    /// Untransformed layout size and offset within the offset parent chain (offsetWidth/Height).
    pub fn layout_size(&self, id: NodeId) -> Option<(f32, f32)> {
        self.layout_result.boxes.get(&(id as u64)).map(|b| (b.width, b.height))
    }

    /// Post-layout float/clear adjustment, applied to one containing block at a time.
    ///
    /// Taffy lays every child in-flow; this pass pins `float: left | right` boxes to the
    /// content edge and pushes `clear` boxes (and everything laid out after them) below the
    /// relevant floats. Limitations (documented in COMPATIBILITY.md): floats need an explicit
    /// width (auto-width floats size like blocks), containers do not auto-expand around
    /// floats, floats never interact across containing blocks, and inline content does not
    /// wrap around a float.
    pub(crate) fn apply_float_clear(&mut self) -> bool {
        match self.layout_tree.as_mut() {
            Some(tree) => apply_float_clear(tree, &mut self.layout_result, &|url| {
                self.images.borrow_mut().get_pixels(url, self.assets.as_ref())
            }),
            None => false,
        }
    }

    /// Show the constraint-validation bubble anchored to `node`, with the browser-ish message the
    /// failing constraint produced. One bubble is live at a time, like a browser.
    pub fn show_validation_bubble(&mut self, node: NodeId, message: impl Into<String>) {
        let message = message.into();
        if self.validation_bubble.as_ref().is_some_and(|b| b.node == node && b.message == message) {
            return;
        }
        self.validation_bubble = Some(ValidationBubble { node, message });
        self.force_repaint = true;
    }

    /// Hide the bubble, either for one control (`Some(node)`) or unconditionally (`None`).
    /// Returns whether a bubble was showing.
    pub fn dismiss_validation_bubble(&mut self, node: Option<NodeId>) -> bool {
        let matches = match (&self.validation_bubble, node) {
            (Some(b), Some(n)) => b.node == n,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if matches {
            self.validation_bubble = None;
            self.force_repaint = true;
        }
        matches
    }

    /// The live bubble `(control, message)`, for the accessibility tree and for tests.
    pub fn validation_bubble(&self) -> Option<(NodeId, &str)> {
        self.validation_bubble.as_ref().map(|b| (b.node, b.message.as_str()))
    }

    /// Where the bubble is painted, in viewport coordinates: below the control when it fits, above
    /// it otherwise, and always inside the viewport.
    pub fn validation_bubble_rect(&self) -> Option<[f32; 4]> {
        let bubble = self.validation_bubble.as_ref()?;
        let control = *self.rects.get(&bubble.node)?;
        let (w, h) = self.bubble_size(&bubble.message, control[2]);
        let gap = 6.0;
        let below = control[1] + control[3] + gap;
        let y = if below + h <= self.viewport.1 - 4.0 { below } else { (control[1] - gap - h).max(4.0) };
        let x = (control[0] + control[2] / 2.0 - w / 2.0).clamp(4.0, (self.viewport.0 - w - 4.0).max(4.0));
        Some([x, y, w, h])
    }

    /// Bubble width and height for a message, measured with the app's text system at `min_w`
    /// (the anchor width) and never wider than the viewport.
    fn bubble_size(&self, message: &str, min_w: f32) -> (f32, f32) {
        let content = self.bubble_content(message);
        let width = min_w.clamp(160.0, (self.viewport.0 - 16.0).max(160.0));
        let (_, text_h) = self.text.borrow_mut().measure(&content, Some(width - 24.0));
        (width, text_h + 18.0)
    }

    /// The bubble's text as inline content in the app's own body font, so the message reads like the
    /// rest of the page rather than a system dialog.
    fn bubble_content(&self, message: &str) -> rendrix_layout::InlineContent {
        let mut style = self
            .doc
            .body()
            .and_then(|b| self.style_of(b))
            .map(|s| (*s).clone())
            .unwrap_or_default();
        style.font_size = 13.0;
        style.line_height = rendrix_css::LineHeight::Px(18.0);
        style.color = self.bubble_colors().1;
        style.text_align = rendrix_css::TextAlign::Left;
        let style = std::sync::Arc::new(style);
        rendrix_layout::InlineContent::new(
            vec![rendrix_layout::InlineRun { text: message.to_string(), style: style.clone(), node: 0, is_break: false }],
            style,
        )
    }

    /// `(background, text)` for the bubble: the app's own text colour as the bubble surface and its
    /// page background as the label, so the bubble follows the app's palette either way round.
    fn bubble_colors(&self) -> (Color, Color) {
        let body = self.doc.body().and_then(|b| self.style_of(b));
        let ink = body.as_ref().map(|s| s.color).unwrap_or(Color::BLACK);
        let paper = body.as_ref().map(|s| s.background_color).filter(|c| c.a > 0.0).unwrap_or(Color::WHITE);
        let surface = Color { a: 0.96, ..ink };
        (surface, paper)
    }

    /// Re-run layout once after floats changed a text block's wrap: line widths moved, so the
    /// heights Taffy computed are stale. Only reached when a float actually overlaps text.
    fn relayout_after_float_wrap(&mut self) {
        if let Some(tree) = self.layout_tree.as_mut() {
            self.layout_result = self.layout.layout(tree, self.viewport, &mut Measurer(&self.text));
            self.apply_float_clear();
        }
    }

    /// Border-box and content-box sizes for `ResizeObserver` box options.
    /// Returns `(border_w, border_h, content_w, content_h)`; `None` when the node
    /// has no box (e.g. `display:none` or a non-element).
    pub fn box_sizes(&self, id: NodeId) -> Option<(f32, f32, f32, f32)> {
        let b = self.layout_result.boxes.get(&(id as u64))?;
        let cw = (b.width - b.padding[1] - b.padding[3] - b.border[1] - b.border[3]).max(0.0);
        let ch = (b.height - b.padding[0] - b.padding[2] - b.border[0] - b.border[2]).max(0.0);
        Some((b.width, b.height, cw, ch))
    }

    /// Layout-resolved `(border, padding)` edge widths in `[top, right, bottom, left]` order.
    pub fn box_insets(&self, id: NodeId) -> Option<([f32; 4], [f32; 4])> {
        let b = self.layout_result.boxes.get(&(id as u64))?;
        Some((b.border, b.padding))
    }

    /// The `resize` an element honours: set, and on a `<textarea>` or a box whose overflow is
    /// not `visible` (as CSS requires).
    pub fn resizable(&self, id: NodeId) -> Option<rendrix_css::Resize> {
        let s = self.style_of(id)?;
        if s.resize == rendrix_css::Resize::None || matches!(s.display, rendrix_css::Display::Inline | rendrix_css::Display::None) {
            return None;
        }
        let clips = !matches!(s.overflow_x, rendrix_css::Overflow::Visible) || !matches!(s.overflow_y, rendrix_css::Overflow::Visible);
        (clips || self.doc.tag(id) == Some("textarea")).then_some(s.resize)
    }

    /// The resizable element whose bottom-right grip is under viewport point `(x, y)`.
    pub fn resize_grip_at(&self, x: f32, y: f32) -> Option<NodeId> {
        let mut cur = self.hit_test(x, y);
        while let Some(n) = cur {
            if self.resizable(n).is_some() {
                if let Some(r) = self.element_rect(n) {
                    let (rx, ry) = (r[0] + r[2], r[1] + r[3]);
                    if x >= rx - RESIZE_GRIP && x <= rx && y >= ry - RESIZE_GRIP && y <= ry {
                        return Some(n);
                    }
                }
            }
            cur = self.doc.parent(n).filter(|p| self.doc.element(*p).is_some());
        }
        None
    }

    /// Set one declaration in an element's `style` attribute, keeping the others.
    pub fn set_inline_property(&mut self, id: NodeId, name: &str, value: &str) {
        let Some(el) = self.doc.element(id) else { return };
        let mut decls: Vec<rendrix_css::Declaration> = el.inline_style.iter().filter(|d| d.name != name).cloned().collect();
        decls.push(rendrix_css::Declaration { name: name.to_string(), value: value.to_string(), important: false });
        let text: Vec<String> = decls.iter().map(|d| format!("{}: {}{}", d.name, d.value, if d.important { " !important" } else { "" })).collect();
        self.doc.set_attr(id, "style", &text.join("; "));
    }

    /// Resize a `resize`-able element so its border box is `w` x `h` CSS px (along the axes it
    /// allows), writing `width`/`height` to its inline style the way a grip drag does.
    pub fn resize_to(&mut self, id: NodeId, w: f32, h: f32) {
        let Some(mode) = self.resizable(id) else { return };
        let Some(style) = self.style_of(id) else { return };
        let Some(b) = self.layout_result.boxes.get(&(id as u64)).cloned() else { return };
        let (rw, rh) = mode.axes();
        let content_box = !matches!(style.box_sizing, rendrix_css::BoxSizing::BorderBox);
        let extra_w = if content_box { b.border[1] + b.border[3] + b.padding[1] + b.padding[3] } else { 0.0 };
        let extra_h = if content_box { b.border[0] + b.border[2] + b.padding[0] + b.padding[2] } else { 0.0 };
        let fmt = |v: f32| format!("{}px", (v * 100.0).round() / 100.0);
        if rw {
            self.set_inline_property(id, "width", &fmt((w.max(RESIZE_GRIP + 2.0) - extra_w).max(0.0)));
        }
        if rh {
            self.set_inline_property(id, "height", &fmt((h.max(RESIZE_GRIP + 2.0) - extra_h).max(0.0)));
        }
    }

    /// Topmost element under a viewport point, honouring clips, transforms, z-order and `pointer-events`.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<NodeId> {
        for h in self.hits.iter().rev() {
            if !h.pointer_events {
                continue;
            }
            let c = h.clip;
            if x < c[0] || y < c[1] || x >= c[0] + c[2] || y >= c[1] + c[3] {
                continue;
            }
            let (lx, ly) = match h.inv {
                Some(m) => mat_apply(m, x, y),
                None => (x, y),
            };
            let r = h.rect;
            if lx >= r[0] && lx < r[0] + r[2] && ly >= r[1] && ly < r[1] + r[3] {
                return Some(h.node);
            }
        }
        None
    }

    pub fn cursor_at(&self, x: f32, y: f32) -> Cursor {
        if let Some(g) = self.resize_grip_at(x, y) {
            return match self.resizable(g).map(|r| r.axes()) {
                Some((true, false)) => Cursor::EwResize,
                Some((false, true)) => Cursor::NsResize,
                _ => Cursor::NwseResize,
            };
        }
        let Some(mut n) = self.hit_test(x, y) else { return Cursor::Default };
        loop {
            if let Some(s) = self.style_of(n) {
                if s.cursor != Cursor::Auto {
                    return s.cursor;
                }
                if self.doc.is_text_control(n) {
                    return Cursor::Text;
                }
                if matches!(self.doc.tag(n), Some("a")) && self.doc.has_attr(n, "href") {
                    return Cursor::Pointer;
                }
            }
            match self.doc.parent(n) {
                Some(p) if self.doc.element(p).is_some() => n = p,
                _ => return Cursor::Default,
            }
        }
    }

    /// Apply a wheel delta at a point to the innermost scrollable container that can move. Returns whether anything scrolled.
    pub fn scroll_by(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> bool {
        let candidates: Vec<ScrollInfo> = self.scrolls.iter().rev().copied().collect();
        // Prefer containers under the pointer, innermost (latest painted) first; the root is the fallback.
        for s in candidates {
            let inside = x >= s.clip[0] && y >= s.clip[1] && x < s.clip[0] + s.clip[2] && y < s.clip[1] + s.clip[3] && x >= s.rect[0] && y >= s.rect[1] && x < s.rect[0] + s.rect[2] && y < s.rect[1] + s.rect[3];
            if !inside {
                continue;
            }
            let (cx, cy) = self.get_scroll(s.node);
            let nx = (cx + dx).clamp(0.0, s.max_x);
            let ny = (cy + dy).clamp(0.0, s.max_y);
            if (nx, ny) != (cx, cy) {
                self.scroll_anim.remove(&s.node);
                self.scroll.borrow_mut().insert(s.node, (nx, ny));
                self.force_repaint = true;
                self.note_user_scroll(s.node);
                return true;
            }
        }
        false
    }

    pub fn content_of(&self, id: NodeId) -> Option<Arc<InlineContent>> {
        fn find(n: &LayoutNode, id: u64) -> Option<Arc<InlineContent>> {
            if n.id == id {
                if let rendrix_layout::LayoutKind::Text(c) = &n.kind {
                    return Some(c.clone());
                }
            }
            n.children.iter().find_map(|c| find(c, id))
        }
        self.layout_tree.as_ref().and_then(|t| find(t, id as u64))
    }

    /// Content-box origin and width of a text control, for converting pointer positions to text offsets.
    pub fn text_origin(&self, id: NodeId) -> Option<(f32, f32, f32)> {
        let b = self.layout_result.boxes.get(&(id as u64))?;
        let r = self.rects.get(&id)?;
        let x = r[0] + b.border[3] + b.padding[3];
        let mut y = r[1] + b.border[0] + b.padding[0];
        let w = b.width - b.border[1] - b.border[3] - b.padding[1] - b.padding[3];
        if self.doc.tag(id) == Some("input") {
            let h = b.height - b.border[0] - b.border[2] - b.padding[0] - b.padding[2];
            y += self.style_of(id).map(|s| single_line_offset(&s, h)).unwrap_or(0.0);
        }
        Some((x, y, w))
    }

    /// Byte offset in a text control's value nearest to a viewport point.
    pub fn text_offset_at(&self, id: NodeId, x: f32, y: f32) -> Option<usize> {
        let content = self.content_of(id)?;
        let (ox, oy, w) = self.text_origin(id)?;
        let single = self.doc.tag(id) == Some("input");
        let scroll = if single { self.input_scroll.borrow().get(&id).copied().unwrap_or(0.0) } else { 0.0 };
        let off = self.text.borrow_mut().hit(&content, if single { None } else { Some(w) }, x - ox + scroll, y - oy);
        // The paragraph for an empty field is the placeholder; its offsets are not value offsets.
        Some(off.min(self.doc.value(id).len()))
    }

    // ------------------------------------------------------------------------------------
    // Style queries
    // ------------------------------------------------------------------------------------

    /// `getComputedStyle(el).getPropertyValue(name)`.
    pub fn computed_value(&self, id: NodeId, name: &str) -> String {
        let Some(s) = self.style_of(id) else { return String::new() };
        let px = |v: f32| format!("{}px", (v * 1000.0).round() / 1000.0);
        let clamp = |[lo, v, hi]: [rendrix_css::Lin; 3]| {
            let t = |l: rendrix_css::Lin| match (l.pct, l.px) {
                (p, x) if p == 0.0 => px(x),
                (p, x) if x == 0.0 => format!("{p}%"),
                (p, x) => format!("calc({p}% + {})", px(x)),
            };
            if lo.px == f32::NEG_INFINITY { format!("min({}, {})", t(v), t(hi)) }
            else if hi.px == f32::INFINITY { format!("max({}, {})", t(lo), t(v)) }
            else { format!("clamp({}, {}, {})", t(lo), t(v), t(hi)) }
        };
        let dim = |d: rendrix_css::Dim| match d {
            rendrix_css::Dim::Auto => "auto".to_string(),
            rendrix_css::Dim::Px(v) => px(v),
            rendrix_css::Dim::Percent(p) => format!("{p}%"),
            rendrix_css::Dim::Calc(p, v) => format!("calc({p}% + {}px)", (v * 1000.0).round() / 1000.0),
            rendrix_css::Dim::FitContent => "fit-content".to_string(),
            rendrix_css::Dim::Clamp(lo, v, hi) => clamp([lo, v, hi]),
            rendrix_css::Dim::Blend(a, b, t) => {
                format!("calc({} * {} + {t} * {})", 1.0 - t, clamp(a), clamp(b))
            }
        };
        let color = |c: Color| {
            let (r, g, b) = ((c.r * 255.0).round(), (c.g * 255.0).round(), (c.b * 255.0).round());
            if c.a >= 1.0 {
                format!("rgb({r}, {g}, {b})")
            } else {
                format!("rgba({r}, {g}, {b}, {})", (c.a * 1000.0).round() / 1000.0)
            }
        };
        if let Some(v) = name.strip_prefix("--") {
            return s.custom.get(&format!("--{v}")).cloned().unwrap_or_default();
        }
        for (i, side) in ["top", "right", "bottom", "left"].iter().enumerate() {
            if name == format!("scroll-margin-{side}") {
                return px(s.scroll_margin[i]);
            }
            if name == format!("scroll-padding-{side}") {
                return dim(s.scroll_padding[i]);
            }
        }
        // Compact 4-side shorthands like browsers (`margin: 10px` not `10px 10px 10px 10px`).
        let sides = |vals: [String; 4]| {
            let [t, r, b, l] = vals;
            if t == r && t == b && t == l {
                t
            } else if t == b && r == l {
                format!("{t} {r}")
            } else if r == l {
                format!("{t} {r} {b}")
            } else {
                format!("{t} {r} {b} {l}")
            }
        };
        let display = match s.display {
            rendrix_css::Display::None => "none",
            rendrix_css::Display::Block => "block",
            rendrix_css::Display::Inline => "inline",
            rendrix_css::Display::InlineBlock => "inline-block",
            rendrix_css::Display::Flex => "flex",
            rendrix_css::Display::InlineFlex => "inline-flex",
            rendrix_css::Display::Grid => "grid",
            rendrix_css::Display::InlineGrid => "inline-grid",
            rendrix_css::Display::Contents => "contents",
            rendrix_css::Display::Table => "table",
            rendrix_css::Display::InlineTable => "inline-table",
            rendrix_css::Display::TableCaption => "table-caption",
            rendrix_css::Display::TableColumnGroup => "table-column-group",
            rendrix_css::Display::TableColumn => "table-column",
            rendrix_css::Display::TableHeaderGroup => "table-header-group",
            rendrix_css::Display::TableRowGroup => "table-row-group",
            rendrix_css::Display::TableFooterGroup => "table-footer-group",
            rendrix_css::Display::TableRow => "table-row",
            rendrix_css::Display::TableCell => "table-cell",
            rendrix_css::Display::ListItem => "list-item",
        };
        let position = match s.position {
            rendrix_css::Position::Static => "static",
            rendrix_css::Position::Relative => "relative",
            rendrix_css::Position::Absolute => "absolute",
            rendrix_css::Position::Fixed => "fixed",
            rendrix_css::Position::Sticky => "sticky",
        };
        let overflow = |o: rendrix_css::Overflow| match o {
            rendrix_css::Overflow::Visible => "visible",
            rendrix_css::Overflow::Hidden => "hidden",
            rendrix_css::Overflow::Scroll => "scroll",
            rendrix_css::Overflow::Auto => "auto",
            rendrix_css::Overflow::Clip => "clip",
        };
        let box_sizing = match s.box_sizing {
            rendrix_css::BoxSizing::ContentBox => "content-box",
            rendrix_css::BoxSizing::BorderBox => "border-box",
        };
        let visibility = match s.visibility {
            rendrix_css::Visibility::Visible => "visible",
            rendrix_css::Visibility::Hidden => "hidden",
            rendrix_css::Visibility::Collapse => "collapse",
        };
        let cursor = match s.cursor {
            rendrix_css::Cursor::Auto => "auto",
            rendrix_css::Cursor::Default => "default",
            rendrix_css::Cursor::Pointer => "pointer",
            rendrix_css::Cursor::Text => "text",
            rendrix_css::Cursor::Move => "move",
            rendrix_css::Cursor::NotAllowed => "not-allowed",
            rendrix_css::Cursor::Grab => "grab",
            rendrix_css::Cursor::Grabbing => "grabbing",
            rendrix_css::Cursor::Crosshair => "crosshair",
            rendrix_css::Cursor::Wait => "wait",
            rendrix_css::Cursor::Help => "help",
            rendrix_css::Cursor::ColResize => "col-resize",
            rendrix_css::Cursor::RowResize => "row-resize",
            rendrix_css::Cursor::EwResize => "ew-resize",
            rendrix_css::Cursor::NsResize => "ns-resize",
            rendrix_css::Cursor::NwseResize => "nwse-resize",
            rendrix_css::Cursor::NeswResize => "nesw-resize",
            rendrix_css::Cursor::ZoomIn => "zoom-in",
            rendrix_css::Cursor::ZoomOut => "zoom-out",
            rendrix_css::Cursor::Progress => "progress",
            rendrix_css::Cursor::Copy => "copy",
            rendrix_css::Cursor::None => "none",
        };
        let pointer_events = match s.pointer_events {
            rendrix_css::PointerEvents::Auto => "auto",
            rendrix_css::PointerEvents::None => "none",
        };
        let text_align = match s.text_align {
            rendrix_css::TextAlign::Left => "left",
            rendrix_css::TextAlign::Right => "right",
            rendrix_css::TextAlign::Center => "center",
            rendrix_css::TextAlign::Justify => "justify",
            rendrix_css::TextAlign::Start => "start",
            rendrix_css::TextAlign::End => "end",
        };
        let flex_direction = match s.flex_direction {
            rendrix_css::FlexDirection::Row => "row",
            rendrix_css::FlexDirection::RowReverse => "row-reverse",
            rendrix_css::FlexDirection::Column => "column",
            rendrix_css::FlexDirection::ColumnReverse => "column-reverse",
        };
        let flex_wrap = match s.flex_wrap {
            rendrix_css::FlexWrap::NoWrap => "nowrap",
            rendrix_css::FlexWrap::Wrap => "wrap",
            rendrix_css::FlexWrap::WrapReverse => "wrap-reverse",
        };
        let align = |a: rendrix_css::Align| match a {
            rendrix_css::Align::Auto => "auto",
            rendrix_css::Align::Normal => "normal",
            rendrix_css::Align::Start => "start",
            rendrix_css::Align::End => "end",
            rendrix_css::Align::FlexStart => "flex-start",
            rendrix_css::Align::FlexEnd => "flex-end",
            rendrix_css::Align::Center => "center",
            rendrix_css::Align::Stretch => "stretch",
            rendrix_css::Align::Baseline => "baseline",
            rendrix_css::Align::SpaceBetween => "space-between",
            rendrix_css::Align::SpaceAround => "space-around",
            rendrix_css::Align::SpaceEvenly => "space-evenly",
        };
        let font_style = match s.font_style {
            rendrix_css::FontStyle::Normal => "normal",
            rendrix_css::FontStyle::Italic => "italic",
            rendrix_css::FontStyle::Oblique => "oblique",
        };
        let text_transform = match s.text_transform {
            rendrix_css::TextTransform::None => "none",
            rendrix_css::TextTransform::Uppercase => "uppercase",
            rendrix_css::TextTransform::Lowercase => "lowercase",
            rendrix_css::TextTransform::Capitalize => "capitalize",
        };
        let white_space = match s.white_space {
            rendrix_css::WhiteSpace::Normal => "normal",
            rendrix_css::WhiteSpace::NoWrap => "nowrap",
            rendrix_css::WhiteSpace::Pre => "pre",
            rendrix_css::WhiteSpace::PreWrap => "pre-wrap",
            rendrix_css::WhiteSpace::PreLine => "pre-line",
        };
        let border_style = |b: rendrix_css::BorderStyle| match b {
            rendrix_css::BorderStyle::None => "none",
            rendrix_css::BorderStyle::Hidden => "hidden",
            rendrix_css::BorderStyle::Solid => "solid",
            rendrix_css::BorderStyle::Dashed => "dashed",
            rendrix_css::BorderStyle::Dotted => "dotted",
            rendrix_css::BorderStyle::Double => "double",
            rendrix_css::BorderStyle::Groove => "groove",
            rendrix_css::BorderStyle::Ridge => "ridge",
            rendrix_css::BorderStyle::Inset => "inset",
            rendrix_css::BorderStyle::Outset => "outset",
            rendrix_css::BorderStyle::Auto => "auto",
        };
        let object_fit = match s.object_fit {
            rendrix_css::ObjectFit::Fill => "fill",
            rendrix_css::ObjectFit::Contain => "contain",
            rendrix_css::ObjectFit::Cover => "cover",
            rendrix_css::ObjectFit::None => "none",
            rendrix_css::ObjectFit::ScaleDown => "scale-down",
        };
        let user_select = match s.user_select {
            rendrix_css::UserSelect::Auto => "auto",
            rendrix_css::UserSelect::None => "none",
            rendrix_css::UserSelect::Text => "text",
            rendrix_css::UserSelect::All => "all",
        };
        let line_height = match s.line_height {
            rendrix_css::LineHeight::Normal => "normal".to_string(),
            rendrix_css::LineHeight::Number(n) => px(n * s.font_size),
            rendrix_css::LineHeight::Px(p) => px(p),
        };
        let decoration_line = {
            let mut parts = Vec::new();
            if s.text_decoration.underline {
                parts.push("underline");
            }
            if s.text_decoration.overline {
                parts.push("overline");
            }
            if s.text_decoration.line_through {
                parts.push("line-through");
            }
            if parts.is_empty() { "none".to_string() } else { parts.join(" ") }
        };
        let box_size = self.layout_result.boxes.get(&(id as u64));
        match name {
            "display" => display.into(),
            "position" => position.into(),
            "float" => match s.float {
                rendrix_css::Float::None => "none",
                rendrix_css::Float::Left => "left",
                rendrix_css::Float::Right => "right",
            }
            .into(),
            "clear" => match s.clear {
                rendrix_css::Clear::None => "none",
                rendrix_css::Clear::Left => "left",
                rendrix_css::Clear::Right => "right",
                rendrix_css::Clear::Both => "both",
            }
            .into(),
            "writing-mode" => match s.writing_mode {
                rendrix_css::WritingMode::HorizontalTb => "horizontal-tb",
                rendrix_css::WritingMode::VerticalRl => "vertical-rl",
                rendrix_css::WritingMode::VerticalLr => "vertical-lr",
            }
            .into(),
            "table-layout" => match s.table_layout {
                rendrix_css::TableLayout::Auto => "auto",
                rendrix_css::TableLayout::Fixed => "fixed",
            }
            .into(),
            "column-count" => s.column_count.map(|n| n.to_string()).unwrap_or_else(|| "auto".into()),
            "column-width" => dim(s.column_width),
            "column-span" => {
                if s.column_span_all {
                    "all".into()
                } else {
                    "none".into()
                }
            }
            "columns" => {
                let w = if matches!(s.column_width, rendrix_css::Dim::Auto) { "auto".to_string() } else { dim(s.column_width) };
                let n = s.column_count.map(|n| n.to_string()).unwrap_or_else(|| "auto".to_string());
                if w == "auto" && n == "auto" {
                    "auto".into()
                } else if w == "auto" {
                    n
                } else if n == "auto" {
                    w
                } else {
                    format!("{w} {n}")
                }
            }
            "box-sizing" => box_sizing.into(),
            "color" => color(s.color),
            "color-scheme" => s.color_scheme.as_str().into(),
            "background-color" => color(s.background_color),
            "background" => color(s.background_color),
            "background-image" => {
                if s.background_images.is_empty() {
                    "none".into()
                } else {
                    s.background_images
                        .iter()
                        .map(|img| match img {
                            rendrix_css::BackgroundImage::Url(u) => format!("url(\"{u}\")"),
                            rendrix_css::BackgroundImage::LinearGradient { angle, stops, repeating, .. } => {
                                let deg = angle * 180.0 / std::f32::consts::PI;
                                let stops = stops
                                    .iter()
                                    .map(|st| {
                                        let c = color(st.color);
                                        match st.pos {
                                            Some(p) => format!("{c} {}%", (p * 100.0).round()),
                                            None => c,
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                format!("{}linear-gradient({deg}deg, {stops})", if *repeating { "repeating-" } else { "" })
                            }
                            rendrix_css::BackgroundImage::RadialGradient { stops, repeating, .. } | rendrix_css::BackgroundImage::ConicGradient { stops, repeating, .. } => {
                                let stops = stops
                                    .iter()
                                    .map(|st| {
                                        let c = color(st.color);
                                        match st.pos {
                                            Some(p) => format!("{c} {}%", (p * 100.0).round()),
                                            None => c,
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                format!("{}{}-gradient({stops})", if *repeating { "repeating-" } else { "" }, if matches!(img, rendrix_css::BackgroundImage::ConicGradient { .. }) { "conic" } else { "radial" })
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            }
            "background-repeat" => s
                .background_repeat
                .iter()
                .map(|r| match r {
                    rendrix_css::BackgroundRepeat::Repeat => "repeat",
                    rendrix_css::BackgroundRepeat::NoRepeat => "no-repeat",
                    rendrix_css::BackgroundRepeat::RepeatX => "repeat-x",
                    rendrix_css::BackgroundRepeat::RepeatY => "repeat-y",
                })
                .collect::<Vec<_>>()
                .join(", "),
            "background-position" => s
                .background_position
                .iter()
                .map(|(x, y)| {
                    let d = |d: &rendrix_css::Dim| match d {
                        rendrix_css::Dim::Px(v) => format!("{v}px"),
                        rendrix_css::Dim::Percent(p) => format!("{p}%"),
                        rendrix_css::Dim::Calc(p, v) => format!("calc({p}% + {v}px)"),
                        _ => "0%".into(),
                    };
                    format!("{} {}", d(x), d(y))
                })
                .collect::<Vec<_>>()
                .join(", "),
            "box-shadow" => {
                if s.box_shadow.is_empty() {
                    "none".into()
                } else {
                    s.box_shadow
                        .iter()
                        .map(|sh| {
                            let mut v = format!("{} {} {} {} {}", px(sh.dx), px(sh.dy), px(sh.blur), px(sh.spread), color(sh.color));
                            if sh.inset {
                                v.push_str(" inset");
                            }
                            v
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            }
            "opacity" => format!("{}", s.opacity),
            "visibility" => visibility.into(),
            "font-size" => px(s.font_size),
            "font-weight" => s.font_weight.to_string(),
            "font-family" => s.font_family.join(", "),
            "font-style" => font_style.into(),
            "line-height" => line_height.clone(),
            "letter-spacing" => px(s.letter_spacing),
            "word-spacing" => px(s.word_spacing),
            "font" => {
                let size_line = format!("{}/{}", px(s.font_size), line_height);
                if font_style == "normal" {
                    format!("{} {} {}", s.font_weight, size_line, s.font_family.join(", "))
                } else {
                    format!("{font_style} {} {} {}", s.font_weight, size_line, s.font_family.join(", "))
                }
            }
            "text-align" => text_align.into(),
            "text-decoration-line" => decoration_line.clone(),
            "text-decoration-style" => "solid".into(),
            "text-decoration-color" => color(s.color),
            "text-decoration" => decoration_line.clone(),
            "text-transform" => text_transform.into(),
            "white-space" => white_space.into(),
            "text-overflow" => {
                if s.text_overflow_ellipsis { "ellipsis".into() } else { "clip".into() }
            }
            "text-shadow" => {
                if s.text_shadow.is_empty() {
                    "none".into()
                } else {
                    s.text_shadow
                        .iter()
                        .map(|sh| format!("{} {} {} {}", px(sh.dx), px(sh.dy), px(sh.blur), color(sh.color)))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            }
            "filter" => serialize_filter(&s.filter),
            "backdrop-filter" | "-webkit-backdrop-filter" => serialize_filter(&s.backdrop_filter),
            "clip-path" => {
                use rendrix_css::ClipPath as CP;
                match &s.clip_path {
                    CP::None => "none".into(),
                    CP::Inset { top, right, bottom, left } => format!("inset({}, {}, {}, {})", dim(*top), dim(*right), dim(*bottom), dim(*left)),
                    CP::Circle { r, cx, cy } => format!("circle({} at {} {})", dim(*r), dim(*cx), dim(*cy)),
                    CP::Ellipse { rx, ry, cx, cy } => format!("ellipse({} {} at {} {})", dim(*rx), dim(*ry), dim(*cx), dim(*cy)),
                    CP::Polygon(pts) => format!("polygon({})", pts.iter().map(|(x, y)| format!("{} {}", dim(*x), dim(*y))).collect::<Vec<_>>().join(", ")),
                }
            }
            "mask-image" | "-webkit-mask-image" | "mask" => s.mask_image.as_deref().map(|u| format!("url(\"{u}\")")).unwrap_or_else(|| "none".into()),
            "caret-color" => s.caret_color.map(color).unwrap_or_else(|| "auto".into()),
            "user-select" => user_select.into(),
            "touch-action" => match s.touch_action { 7 => "auto".to_string(), 0 => "none".to_string(), m => [(1u8, "pan-x"), (2, "pan-y"), (4, "pinch-zoom")].iter().filter(|(b, _)| m & b != 0).map(|(_, n)| *n).collect::<Vec<_>>().join(" ") },
            "list-style-type" => {
                if s.list_style_none { "none".into() } else { "disc".into() }
            }
            "width" => box_size.map(|b| px(b.width - if s.box_sizing == rendrix_css::BoxSizing::ContentBox { b.padding[1] + b.padding[3] + b.border[1] + b.border[3] } else { 0.0 })).unwrap_or_else(|| dim(s.width)),
            "height" => box_size.map(|b| px(b.height - if s.box_sizing == rendrix_css::BoxSizing::ContentBox { b.padding[0] + b.padding[2] + b.border[0] + b.border[2] } else { 0.0 })).unwrap_or_else(|| dim(s.height)),
            "min-width" => dim(s.min_width),
            "min-height" => dim(s.min_height),
            "max-width" => dim(s.max_width),
            "max-height" => dim(s.max_height),
            "aspect-ratio" => s.aspect_ratio.map(|v| format!("{v}")).unwrap_or_else(|| "auto".into()),
            "margin" => sides([dim(s.margin[0]), dim(s.margin[1]), dim(s.margin[2]), dim(s.margin[3])]),
            "margin-top" => dim(s.margin[0]),
            "margin-right" => dim(s.margin[1]),
            "margin-bottom" => dim(s.margin[2]),
            "margin-left" => dim(s.margin[3]),
            "padding" => sides([dim(s.padding[0]), dim(s.padding[1]), dim(s.padding[2]), dim(s.padding[3])]),
            "padding-top" => dim(s.padding[0]),
            "padding-right" => dim(s.padding[1]),
            "padding-bottom" => dim(s.padding[2]),
            "padding-left" => dim(s.padding[3]),
            "inset" => sides([dim(s.inset[0]), dim(s.inset[1]), dim(s.inset[2]), dim(s.inset[3])]),
            "top" => dim(s.inset[0]),
            "right" => dim(s.inset[1]),
            "bottom" => dim(s.inset[2]),
            "left" => dim(s.inset[3]),
            "border-width" => sides([px(s.border_width[0]), px(s.border_width[1]), px(s.border_width[2]), px(s.border_width[3])]),
            "border-top-width" => px(s.border_width[0]),
            "border-right-width" => px(s.border_width[1]),
            "border-bottom-width" => px(s.border_width[2]),
            "border-left-width" => px(s.border_width[3]),
            "border-style" => sides([
                border_style(s.border_style[0]).to_string(),
                border_style(s.border_style[1]).to_string(),
                border_style(s.border_style[2]).to_string(),
                border_style(s.border_style[3]).to_string(),
            ]),
            "border-top-style" => border_style(s.border_style[0]).into(),
            "border-right-style" => border_style(s.border_style[1]).into(),
            "border-bottom-style" => border_style(s.border_style[2]).into(),
            "border-left-style" => border_style(s.border_style[3]).into(),
            "border-color" => sides([color(s.border_color[0]), color(s.border_color[1]), color(s.border_color[2]), color(s.border_color[3])]),
            "border-top-color" => color(s.border_color[0]),
            "border-right-color" => color(s.border_color[1]),
            "border-bottom-color" => color(s.border_color[2]),
            "border-left-color" => color(s.border_color[3]),
            "border" => format!(
                "{} {} {}",
                sides([px(s.border_width[0]), px(s.border_width[1]), px(s.border_width[2]), px(s.border_width[3])]),
                sides([
                    border_style(s.border_style[0]).to_string(),
                    border_style(s.border_style[1]).to_string(),
                    border_style(s.border_style[2]).to_string(),
                    border_style(s.border_style[3]).to_string(),
                ]),
                sides([color(s.border_color[0]), color(s.border_color[1]), color(s.border_color[2]), color(s.border_color[3])]),
            ),
            "border-radius" => sides([dim(s.border_radius[0]), dim(s.border_radius[1]), dim(s.border_radius[2]), dim(s.border_radius[3])]),
            "border-top-left-radius" => dim(s.border_radius[0]),
            "border-top-right-radius" => dim(s.border_radius[1]),
            "border-bottom-right-radius" => dim(s.border_radius[2]),
            "border-bottom-left-radius" => dim(s.border_radius[3]),
            "outline-width" => px(s.outline_width),
            "outline-style" => border_style(s.outline_style).into(),
            "outline-color" => color(s.outline_color),
            "outline-offset" => px(s.outline_offset),
            "outline" => format!(
                "{} {} {}",
                px(s.outline_width),
                border_style(s.outline_style),
                color(s.outline_color),
            ),
            "z-index" => s.z_index.map(|z| z.to_string()).unwrap_or_else(|| "auto".into()),
            "overflow" => {
                let x = overflow(s.overflow_x);
                let y = overflow(s.overflow_y);
                if x == y { x.into() } else { format!("{x} {y}") }
            },
            "overflow-x" => overflow(s.overflow_x).into(),
            "overflow-y" => overflow(s.overflow_y).into(),
            "cursor" => cursor.into(),
            "pointer-events" => pointer_events.into(),
            "flex-direction" => flex_direction.into(),
            "flex-wrap" => flex_wrap.into(),
            "flex-flow" => format!("{flex_direction} {flex_wrap}"),
            "flex-grow" => format!("{}", s.flex_grow),
            "flex-shrink" => format!("{}", s.flex_shrink),
            "flex-basis" => dim(s.flex_basis),
            "flex" => format!("{} {} {}", s.flex_grow, s.flex_shrink, dim(s.flex_basis)),
            "order" => format!("{}", s.order),
            "align-items" => align(s.align_items).into(),
            "align-self" => align(s.align_self).into(),
            "align-content" => align(s.align_content).into(),
            "justify-content" => align(s.justify_content).into(),
            "justify-items" => align(s.justify_items).into(),
            "justify-self" => align(s.justify_self).into(),
            "row-gap" => dim(s.row_gap),
            "column-gap" => dim(s.column_gap),
            "gap" => {
                let r = dim(s.row_gap);
                let c = dim(s.column_gap);
                if r == c { r } else { format!("{r} {c}") }
            },
            "object-fit" => object_fit.into(),
            "content" => s.content.clone().map(|v| format!("\"{v}\"")).unwrap_or_else(|| "normal".into()),
            "transform" => {
                if s.transform.is_empty() {
                    "none".into()
                } else {
                    let m = rendrix_css::animation::transform_matrix(&s.transform, s.transform_origin, 0.0, 0.0);
                    format!("matrix({}, {}, {}, {}, {}, {})", m[0], m[1], m[2], m[3], m[4], m[5])
                }
            }
            "transform-origin" => format!("{} {}", dim(s.transform_origin.0), dim(s.transform_origin.1)),
            _ => String::new(),
        }
    }
}

/// One containing block of the float/clear post-pass; see
/// [`Engine::apply_float_clear`].
///
/// Returns whether a text block's float wrap changed, in which case the caller has to lay the
/// tree out once more (the wrap changes line widths, so heights and positions depend on it).
fn apply_float_clear(tree: &mut LayoutNode, out: &mut LayoutResult, image: &dyn Fn(&str) -> Option<ImageEntry>) -> bool {
    use rendrix_css::{Clear, Float};

    fn adjust(parent: &mut LayoutNode, out: &mut LayoutResult, image: &dyn Fn(&str) -> Option<ImageEntry>) -> bool {
        // Floats and clears only re-arrange a container's own children. When none of this
        // parent's children float or clear, the pass is a no-op for it: skip the child
        // collect + sort entirely (the per-parent sort was a whole-tree cost on every
        // layout, dominate or not) and only keep descending.
        let relevant = parent.children.iter().any(|c| {
            c.style.float != Float::None || c.style.clear != Clear::None
        });
        if !relevant {
            return parent.children.iter_mut().fold(false, |changed, c| adjust(c, out, image) || changed);
        }
        if let Some(pbox) = out.boxes.get(&parent.id).copied() {
            let cx = pbox.border[3] + pbox.padding[3];
            let cw = (pbox.width - pbox.border[1] - pbox.border[3] - pbox.padding[1] - pbox.padding[3]).max(0.0);
            let mut kids: Vec<(u64, f32, f32)> = parent
                .children
                .iter()
                .filter(|c| out.boxes.contains_key(&c.id))
                .map(|c| {
                    let b = &out.boxes[&c.id];
                    (c.id, b.y, b.x)
                })
                .collect();
            kids.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap().then(a.2.partial_cmp(&b.2).unwrap()));
            let mut push = 0.0f32;
            // Floats are out of flow: their space is handed back to the siblings after them, which
            // is what lets text start at the top of the block and flow *beside* the float.
            let mut pull = 0.0f32;
            let (mut left_bottom, mut right_bottom) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
            // Floats placed in this block so far: floats pack side by side on a line.
            let mut placed: Vec<FloatRect> = Vec::new();
            for (id, _, _) in kids {
                let Some(st) = parent.children.iter().find(|c| c.id == id).map(|c| c.style.clone()) else { continue };
                let floating = st.float != Float::None;
                let Some(b) = out.boxes.get_mut(&id) else { continue };
                b.y += push - if floating { 0.0 } else { pull };
                let req = match st.clear {
                    Clear::Left => left_bottom,
                    Clear::Right => right_bottom,
                    Clear::Both => left_bottom.max(right_bottom),
                    Clear::None => f32::NEG_INFINITY,
                };
                if b.y < req {
                    let dy = req - b.y;
                    b.y += dy;
                    push += dy;
                }
                match st.float {
                    Float::Left | Float::Right => {
                        // The in-flow y the float would have without the siblings above it: a
                        // float starts from the top of the block, not below the previous float.
                        let (x, y) = place_float(b.width, b.height, b.y - push - pull, st.float, &placed, cx, cw);
                        b.x = x;
                        b.y = y;
                        placed.push(FloatRect { x, y, w: b.width, h: b.height });
                        match st.float {
                            Float::Left => left_bottom = left_bottom.max(y + b.height),
                            _ => right_bottom = right_bottom.max(y + b.height),
                        }
                        pull += b.height;
                    }
                    Float::None => {}
                }
            }
        }
        let mut changed = wrap_text_around_floats(parent, out, image);
        // A block that only wrapped floats keeps the content height its in-flow children need,
        // even though the floats now sit beside them (browsers exclude floats from auto height).
        {
            if let Some(pb) = out.boxes.get(&parent.id).copied() {
                if matches!(parent.style.height, rendrix_css::Dim::Auto) {
                    let mut bottom = 0.0f32;
                    for c in &parent.children {
                        if c.style.float != Float::None {
                            continue;
                        }
                        if let Some(b) = out.boxes.get(&c.id) {
                            bottom = bottom.max(b.y + b.height);
                        }
                    }
                    if bottom > 0.0 {
                        let height = bottom + pb.padding[2] + pb.border[2];
                        if let Some(b) = out.boxes.get_mut(&parent.id) {
                            b.height = height;
                        }
                    }
                }
            }
        }
        for c in &mut parent.children {
            changed |= adjust(c, out, image);
        }
        changed
    }

    adjust(tree, out, image)
}

/// A placed float, in containing-block coordinates.
#[derive(Debug, Clone, Copy)]
struct FloatRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Where a float of `w` x `h` goes: the highest line at or below `top` with room for it on its
/// side, beside the floats already placed (CSS 2.1 float placement — a float's top is never
/// above an earlier float's top, and it takes the first gap on that line that fits).
fn place_float(w: f32, h: f32, top: f32, side: rendrix_css::Float, placed: &[FloatRect], cx: f32, cw: f32) -> (f32, f32) {
    use rendrix_css::Float;
    let left = side == Float::Left;
    // Candidate lines: the float's own in-flow top, and the bottom edge of every float that
    // could still be in the way.
    let mut lines: Vec<f32> = vec![top];
    lines.extend(placed.iter().filter(|p| p.y + p.h > top).map(|p| p.y + p.h));
    lines.sort_by(f32::total_cmp);
    lines.dedup();
    for y in lines {
        let mut x = if left { cx } else { cx + cw - w };
        // Slide along the line past every float that overlaps it vertically.
        for _ in 0..64 {
            let mut blocked = false;
            for p in placed {
                if p.y < y + h && p.y + p.h > y {
                    let overlaps = p.x < x + w && x < p.x + p.w;
                    if overlaps {
                        x = if left { p.x + p.w } else { p.x - w };
                        blocked = true;
                    }
                }
            }
            if !blocked {
                break;
            }
        }
        let fits = if left { x + w <= cx + cw + 0.01 } else { x >= cx - 0.01 };
        if fits {
            return (x, y);
        }
    }
    // No line has room: under the last float on this side.
    let (x, y) = (if left { cx } else { cx + cw - w }, top);
    let bottom = placed.iter().map(|p| p.y + p.h).fold(top, f32::max);
    (x, bottom)
}

/// Scan each bitmap once per float pass, sharing the silhouette across paragraphs.
/// Row edges are fractions of image width and scale with the float's used size.
struct FloatShape {
    basic: rendrix_css::ClipPath,
    rows: Option<Vec<Option<(f32, f32)>>>,
}

impl FloatShape {
    fn new(style: &rendrix_css::ComputedStyle, image: &dyn Fn(&str) -> Option<ImageEntry>) -> Self {
        let rows = style.shape_image.as_deref().and_then(image).map(|bitmap| {
            let width = bitmap.width as usize;
            let visible = |pixel: &[u8]| pixel[3] as f32 / 255.0 > style.shape_image_threshold;
            bitmap.rgba.chunks_exact(width * 4).map(|row| {
                let left = row.chunks_exact(4).position(visible)?;
                let right = row.chunks_exact(4).rposition(visible)? + 1;
                Some((left as f32 / width as f32, right as f32 / width as f32))
            }).collect()
        });
        Self { basic: style.shape_outside.clone(), rows }
    }

    fn span(&self, w: f32, h: f32, y0: f32, y1: f32) -> Option<(f32, f32)> {
        let Some(rows) = &self.rows else { return shape_span(&self.basic, w, h, y0, y1) };
        if h <= 0.0 || y1 <= 0.0 || y0 >= h { return None; }
        let first = (y0.max(0.0) / h * rows.len() as f32).floor() as usize;
        let end = (y1.min(h) / h * rows.len() as f32).ceil() as usize;
        rows[first..end].iter().flatten().copied()
            .reduce(|(l, r), (x, y)| (l.min(x), r.max(y)))
            .map(|(l, r)| (l * w, r * w))
    }
}

/// Give the text inside a block that sits next to floats the exclusion bands its lines flow
/// around, in paragraph coordinates. Only the `float: left | right` boxes of this block are
/// considered (floats never reach across containing blocks), which is the common case: text after
/// a floated image or callout in the same block.
fn wrap_text_around_floats(parent: &mut LayoutNode, out: &LayoutResult, image: &dyn Fn(&str) -> Option<ImageEntry>) -> bool {
    use rendrix_css::Float;

    let floats: Vec<([f32; 2], f32, f32, Float, FloatShape)> = parent
        .children
        .iter()
        .filter(|c| c.style.float != Float::None)
        .filter_map(|c| out.boxes.get(&c.id).map(|b| ([b.x, b.y], b.width, b.height, c.style.float, FloatShape::new(&c.style, image))))
        .collect();
    if floats.is_empty() {
        return false;
    }
    let mut changed = false;
    for child in &mut parent.children {
        changed |= wrap_subtree(child, &floats, out);
    }
    changed
}

/// Horizontal extent of the part of a float shape intersecting a line box.
fn shape_span(shape: &rendrix_css::ClipPath, w: f32, h: f32, y0: f32, y1: f32) -> Option<(f32, f32)> {
    use rendrix_css::{ClipPath, Dim};
    if y1 <= 0.0 || y0 >= h { return None; }
    let x = |d: Dim| d.resolve(w).unwrap_or_default();
    let y = |d: Dim| d.resolve(h).unwrap_or_default();
    let ellipse = |cx: f32, cy: f32, rx: f32, ry: f32| {
        if rx <= 0.0 || ry <= 0.0 { return None; }
        let dy = (cy.clamp(y0, y1) - cy) / ry;
        let dx = rx * (1.0 - dy * dy).max(0.0).sqrt();
        (dx > 0.0).then_some((cx - dx, cx + dx))
    };
    let (l, r) = match shape {
        ClipPath::None => (0.0, w),
        ClipPath::Inset { top, right, bottom, left } => {
            if y1 <= y(*top) || y0 >= h - y(*bottom) { return None; }
            (x(*left), w - x(*right))
        }
        ClipPath::Circle { r, cx, cy } => {
            let radius = r.resolve(w.hypot(h) / std::f32::consts::SQRT_2)?;
            ellipse(x(*cx), y(*cy), radius, radius)?
        }
        ClipPath::Ellipse { rx, ry, cx, cy } => ellipse(x(*cx), y(*cy), x(*rx), y(*ry))?,
        ClipPath::Polygon(points) => {
            let (mut lo, mut hi) = (w, 0.0f32);
            for (&(ax, ay), &(bx, by)) in points.iter().zip(points.iter().cycle().skip(1)) {
                let (ax, ay, bx, by) = (x(ax), y(ay), x(bx), y(by));
                if ay.max(by) < y0 || ay.min(by) > y1 { continue; }
                for edge in [y0, y1] {
                    let t = if ay == by { 0.0 } else { ((edge - ay) / (by - ay)).clamp(0.0, 1.0) };
                    let pos = ax + t * (bx - ax);
                    lo = lo.min(pos);
                    hi = hi.max(pos);
                }
            }
            (lo, hi)
        }
    };
    (r.min(w) > l.max(0.0)).then_some((l.max(0.0), r.min(w)))
}

/// Apply the bands to every text node under `node`, accumulating offsets so the bands land in the
/// text node's own paragraph coordinates.
fn wrap_subtree(node: &mut LayoutNode, floats: &[([f32; 2], f32, f32, rendrix_css::Float, FloatShape)], out: &LayoutResult) -> bool {
    use rendrix_css::Float;
    use rendrix_layout::{FloatBand, FloatWrap};

    let Some(b) = out.boxes.get(&node.id).copied() else { return false };
    let content_x = b.x + b.border[3] + b.padding[3];
    let content_y = b.y + b.border[0] + b.padding[0];
    let mut changed = false;
    match &mut node.kind {
        rendrix_layout::LayoutKind::Text(content) => {
            let mut bands: Vec<FloatBand> = Vec::new();
            let shaped = floats.iter().any(|f| f.4.rows.is_some() || f.4.basic != rendrix_css::ClipPath::None);
            if shaped {
                let line = content.container.line_height.resolve(content.container.font_size).max(1.0);
                let end = floats.iter().map(|f| f.0[1] + f.2 - content_y).fold(0.0, f32::max);
                // Include empty bands so a line above an inset shape cannot consume the paragraph.
                let rows = ((end / line).ceil() as usize).min(4096);
                for row in 0..rows {
                    let top = row as f32 * line;
                    let bottom = (row + 1) as f32 * line;
                    let mut band = FloatBand { top, bottom, left: 0.0, right: 0.0 };
                    for &([fx, fy], fw, fh, side, ref shape) in floats {
                        let y = content_y + top - fy;
                        if let Some((l, r)) = shape.span(fw, fh, y, y + line) {
                            if side == Float::Left {
                                band.left = band.left.max(fx + r - content_x);
                            } else {
                                band.right = band.right.max(content_x + b.width - fx - l);
                            }
                        }
                    }
                    bands.push(band);
                }
            }
            for &([fx, fy], fw, fh, side, _) in floats.iter().filter(|_| !shaped) {
                let top = fy - content_y;
                let bottom = top + fh;
                if bottom <= 0.0 {
                    continue;
                }
                let left = if side == Float::Left { (fx + fw - content_x).max(0.0) } else { 0.0 };
                let right = if side == Float::Right { (content_x + b.width - fx).max(0.0) } else { 0.0 };
                if left > 0.0 || right > 0.0 {
                    bands.push(FloatBand { top: top.max(0.0), bottom, left, right });
                }
            }

            bands.sort_by(|a, b| a.top.total_cmp(&b.top));
            // Merge overlapping floats into non-overlapping bands: a line beside two floats gets the
            // wider of the two insets on each side.
            let mut merged: Vec<FloatBand> = Vec::with_capacity(bands.len());
            for band in bands {
                match merged.last_mut() {
                    Some(last) if band.top < last.bottom => {
                        let old_bottom = last.bottom;
                        last.bottom = last.bottom.max(band.bottom);
                        last.left = last.left.max(band.left);
                        last.right = last.right.max(band.right);
                        if band.bottom > old_bottom {
                            last.bottom = band.bottom;
                        }
                    }
                    _ => merged.push(band),
                }
            }
            let previous = content.float_wrap.as_deref().cloned().unwrap_or_default();
            if previous.bands != merged {
                let wrap = std::sync::Arc::new(FloatWrap { bands: merged });
                if let rendrix_layout::LayoutKind::Text(slot) = &mut node.kind {
                    *slot = std::sync::Arc::new((**slot).clone().with_float_wrap(wrap));
                }
                changed = true;
            }
        }
        _ => {
            for child in &mut node.children {
                changed |= wrap_subtree(child, floats, out);
            }
        }
    }
    changed
}

/// Single-line text controls centre their line box vertically in the content box, as browsers
/// do: a 34px-tall `<input>` with 14px text puts the text in the middle, not at the top.
pub(crate) fn single_line_offset(style: &rendrix_css::ComputedStyle, content_h: f32) -> f32 {
    let line = style.line_height.resolve(style.font_size);
    ((content_h - line) * 0.5).max(0.0)
}

fn serialize_filter(ops: &[rendrix_css::FilterOp]) -> String {
    if ops.is_empty() {
        return "none".into();
    }
    ops.iter()
        .map(|op| match op {
            rendrix_css::FilterOp::Blur(r) => format!("blur({}px)", (r * 1000.0).round() / 1000.0),
            rendrix_css::FilterOp::Brightness(b) => format!("brightness({b})"),
            rendrix_css::FilterOp::Grayscale(g) => format!("grayscale({g})"),
            rendrix_css::FilterOp::Contrast(x) => format!("contrast({x})"),
            rendrix_css::FilterOp::Saturate(x) => format!("saturate({x})"),
            rendrix_css::FilterOp::Invert(x) => format!("invert({x})"),
            rendrix_css::FilterOp::Sepia(x) => format!("sepia({x})"),
            rendrix_css::FilterOp::Opacity(x) => format!("opacity({x})"),
            rendrix_css::FilterOp::HueRotate(a) => format!("hue-rotate({}deg)", (a.to_degrees() * 1000.0).round() / 1000.0),
            rendrix_css::FilterOp::DropShadow { dx, dy, sigma, color } => {
                let c = |v: f32| (v * 255.0).round();
                format!("drop-shadow(rgba({}, {}, {}, {}) {dx}px {dy}px {}px)", c(color.r), c(color.g), c(color.b), color.a, sigma * 2.0)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests;
