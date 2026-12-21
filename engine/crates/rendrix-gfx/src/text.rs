//! Text shaping and measurement on top of cosmic-text, with a paragraph cache.
//!
//! A [`Paragraph`] is the shaped, wrapped result for one `(content, width)` pair. Measurement during
//! layout and drawing during paint hit the same cache, so text is shaped once per change.

use cosmic_text::{Align, Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight, Wrap};
use cosmic_text::fontdb;
use rendrix_css::{FontStyle, TextAlign, TextTransform, TextWrapStyle, WhiteSpace, WordBreak};
use rendrix_layout::{FloatWrap, InlineContent, InlineRun, TextMeasurer};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub struct GlyphInfo {
    pub glyph: cosmic_text::LayoutGlyph,
    /// Baseline of the line, relative to the paragraph's top.
    pub line_y: f32,
    pub run: usize,
}

/// A horizontal span of one run on one line (used for decorations and selection geometry).
#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub run: usize,
    pub x: f32,
    pub w: f32,
    pub line_y: f32,
    pub line_top: f32,
    pub line_height: f32,
}

pub struct Paragraph {
    pub width: f32,
    pub height: f32,
    /// Number of visual lines produced by shaping (one per `layout_runs()` entry,
    /// including empty ones). Cached once at build time so the one-line reuse
    /// check in [`TextSystem::paragraph`] needs no per-lookup allocation/hash.
    pub line_count: usize,
    pub glyphs: Vec<GlyphInfo>,
    pub segments: Vec<Segment>,
    pub text: String,
    buffer: Option<Buffer>,
    /// True when the lines flow around floats. Such a paragraph carries no single shaped buffer:
    /// every glyph has its final position and an absolute byte offset, so caret, hit testing and
    /// selection are answered from the glyphs themselves.
    pub float_wrapped: bool,
    /// Byte offset in `text` where each cosmic line (split on '\n') starts.
    line_starts: Vec<usize>,
    /// Width constraint the buffer was shaped with (`None` = unconstrained).
    /// Paint/layout reuse a cached paragraph only for requested widths this
    /// fits, so coarse cache keys can never produce an overflowing paragraph.
    pub wrap: Option<f32>,
}

pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub is_color: bool,
    /// RGBA8, premultiplied alpha.
    pub rgba: Vec<u8>,
}

#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct ParaKey {
    content: u64,
    width_bits: u32,
}

/// Paragraph cache capacity. When full the least-recently-used entry is evicted
/// (never a full `clear()`, so a shaping storm cannot drop the whole hot set).
///
/// Sized to hold a full first-frame key set: a ~1000-item list shapes ~10k distinct
/// `(content, width)` paragraphs during layout, so the old 2048 entry cap evicted
/// most of them before paint/rAF lookups could hit. The cache grows only to what an
/// app actually uses, so small apps still pay nothing.
pub const PARA_CACHE_CAP: usize = 8192;
/// Width quantisation step for the paragraph cache: widths falling in the same
/// step share one shaping. Shaping always uses the step's floor, so a cached
/// paragraph was wrapped at a width ≤ the requested one and can never overflow
/// it (at most it keeps one extra break near a bucket boundary).
pub const PARA_CACHE_QUANT: f32 = 0.5;

/// Minimum number of not-yet-shaped contents before [`TextSystem::prewarm_parallel`]
/// uses worker threads. Below this, shaping on demand is cheaper.
pub const PREWARM_PARALLEL_MIN: usize = 16;

/// Compile-time proof that the prewarm pipeline can cross threads: the font database,
/// built paragraphs and inline contents are plain data (`Arc` contents are shared, not
/// owned by the workers).
#[allow(dead_code)]
fn assert_prewarm_types_are_send() {
    fn is_send<T: Send>() {}
    is_send::<Arc<Paragraph>>();
    is_send::<FontSeed>();
    is_send::<ShapedText>();
    is_send::<TextSystem>();
    is_send::<fontdb::Database>();
    is_send::<Paragraph>();
    is_send::<HashSet<String>>();
    is_send::<Arc<InlineContent>>();
}

/// Quantise a layout width down to the cache grid. Non-finite/negative widths
/// (should not happen) map to zero instead of producing garbage keys.
fn quantize_width(w: f32) -> f32 {
    if !w.is_finite() {
        return 0.0;
    }
    ((w / PARA_CACHE_QUANT).floor() * PARA_CACHE_QUANT).max(0.0)
}

fn width_bits(q: f32) -> u32 {
    // `q` is already a multiple of PARA_CACHE_QUANT, so this is exact for any
    // realistic viewport width.
    ((q / PARA_CACHE_QUANT).round() as u32).wrapping_add(1)
}

struct CacheEntry {
    para: Arc<Paragraph>,
    last_used: u64,
}

/// Clone source for a content: the first fully shaped paragraph built for it. Every later
/// width variant (min-content, max-content, definite) re-wraps a clone of its `Buffer`
/// instead of re-running rustybuzz, which cosmic-text makes safe because `BufferLine`
/// clones carry the cached `ShapeLine` and `set_size` only re-runs the (cheap) wrapping.
struct TemplateEntry {
    para: Arc<Paragraph>,
    last_used: u64,
}

/// What the font-DB loader thread sends back to the owning `TextSystem`.
struct FontDbLoad {
    cache_hit: bool,
    locale: String,
    db: fontdb::Database,
    /// Loader-side duration, so the reported figure is the load itself, not the
    /// main-thread wait for it.
    elapsed_nanos: u64,
}

/// Font-DB loading state. `new()` (native) starts the load on a background thread so it
/// overlaps DOM parse + JS evaluation on the startup path; `ensure_loaded` joins it before
/// the first font use. Nothing outside `TextSystem` can observe the difference.
enum FontState {
    Loading(std::sync::mpsc::Receiver<FontDbLoad>),
    Loaded,
}

/// The fonts of a [`TextSystem`], for another one to shape and rasterise exactly the same with.
pub struct FontSeed {
    locale: String,
    db: fontdb::Database,
    installed: HashSet<String>,
}

/// The shaped text of one display list, by content and width. See [`TextSystem::shape_list`].
#[derive(Default)]
pub struct ShapedText(HashMap<(usize, u32), Arc<Paragraph>>);

impl ShapedText {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

pub struct TextSystem {
    /// Private: every consumer goes through `ensure_loaded` so the background DB load
    /// cannot be bypassed. Same-crate tests use the `fonts()` accessor.
    fonts: FontSystem,
    font_state: FontState,
    swash: SwashCache,
    // Integer keys hashed once per text measurement: a fast hasher (see `IdHasher`).
    cache: HashMap<ParaKey, CacheEntry, rendrix_layout::IdBuildHasher>,
    /// One fully shaped paragraph per content key (the rewrap clone source).
    templates: rendrix_layout::IdMap<TemplateEntry>,
    clock: u64,
    installed: HashSet<String>,
    /// Stats for tests/profiling.
    /// Full rustybuzz shapes (one per content; later widths re-wrap instead).
    pub shape_count: usize,
    /// Paragraph builds served by cloning a template and re-wrapping (no rustybuzz).
    pub rewrap_count: usize,
    /// Paragraph-cache lookups served without shaping.
    pub cache_hits: usize,
    /// Cumulative nanoseconds spent in full rustybuzz shaping ([`TextSystem::build`]'s
    /// expensive path). Additive and monotonic; `rendrix-core` snapshots it per frame to
    /// attribute startup/first-frame cost to text shaping.
    pub shape_nanos: u64,
    /// Cumulative nanoseconds spent in template clone + re-wrap builds.
    pub rewrap_nanos: u64,
    /// Raised whenever the set of fonts changes.
    font_revision: u64,
    /// Text of the list being drawn, shaped by the system that laid it out.
    given: ShapedText,
}

// Phase timers for the startup breakdown in `rendrix-runtime bench`. They live here because the
// font DB is opened inside `TextSystem::new`, before a `Session` or `Engine` exists. Thread-local
// so independent sessions/bench threads cannot contaminate each other's observation.
thread_local! {
    static FONT_DB_LOAD_NANOS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static FONT_DB_CACHE_HIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Nanoseconds spent loading/rebuilding the font database in the most recent `TextSystem::new()`.
pub fn last_font_db_load_nanos() -> u64 {
    FONT_DB_LOAD_NANOS.with(|c| c.get())
}

/// Whether the most recent `TextSystem::new()` was served by the on-disk font-DB cache.
pub fn last_font_db_cache_hit() -> bool {
    FONT_DB_CACHE_HIT.with(|c| c.get())
}

impl Default for TextSystem {
    fn default() -> Self {
        TextSystem::new()
    }
}

/// Exact replica of what `FontSystem::new()` does to the database on a cache miss, minus
/// the parts that need the `FontSystem` itself: scan system fonts, then install the same
/// generic-family defaults cosmic-text configures (and that `load_font_db_cache` mirrors
/// on the way back in). Building the `Database` off the main thread and the `FontSystem`
/// on it is bit-for-bit what `FontSystem::new()` would have produced.
fn scan_font_db() -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    db.set_monospace_family("Noto Sans Mono");
    db.set_sans_serif_family("Open Sans");
    db.set_serif_family("DejaVu Serif");
    #[cfg(any(target_os = "android", target_os = "ios"))]
    install_mobile_fonts(&mut db);
    db
}

/// `fontdb` knows no system font directories for Android or iOS, and neither platform has the
/// desktop generic families. Scan the platform directories (for script coverage) and ship Inter so
/// the default family always resolves.
#[cfg(any(target_os = "android", target_os = "ios"))]
fn install_mobile_fonts(db: &mut fontdb::Database) {
    #[cfg(target_os = "android")]
    let (dirs, serif, mono): (&[&str], &str, &str) = (&["/system/fonts", "/product/fonts"], "Noto Serif", "Droid Sans Mono");
    #[cfg(target_os = "ios")]
    let (dirs, serif, mono): (&[&str], &str, &str) = (&["/System/Library/Fonts"], "Times New Roman", "Menlo");
    for dir in dirs {
        db.load_fonts_dir(dir);
    }
    db.load_font_data(include_bytes!("../fonts/Inter_400Regular.ttf").to_vec());
    db.load_font_data(include_bytes!("../fonts/Inter_700Bold.ttf").to_vec());
    let has = |db: &fontdb::Database, name: &str| db.faces().any(|f| f.families.iter().any(|(n, _)| n == name));
    let serif = if has(db, serif) { serif } else { "Inter" };
    let mono = if has(db, mono) { mono } else { "Inter" };
    db.set_sans_serif_family("Inter");
    db.set_serif_family(serif);
    db.set_monospace_family(mono);
    db.set_cursive_family("Inter");
    db.set_fantasy_family("Inter");
}

/// Cache hit or full scan, in either case producing the same database `FontSystem::new()`
/// would have. Runs on the loader thread; the result is plain data and crosses back safely.
fn load_font_db(locale: &str, path: Option<&std::path::Path>) -> FontDbLoad {
    let start = std::time::Instant::now();
    if let Some(db) = path.and_then(|p| load_font_db_cache(locale, p)) {
        return FontDbLoad { cache_hit: true, locale: locale.to_string(), db, elapsed_nanos: start.elapsed().as_nanos() as u64 };
    }
    let db = scan_font_db();
    if let Some(path) = path {
        save_font_db_cache(locale, &db, path);
    }
    FontDbLoad { cache_hit: false, locale: locale.to_string(), db, elapsed_nanos: start.elapsed().as_nanos() as u64 }
}

fn build_installed(fonts: &FontSystem) -> HashSet<String> {
    fonts
        .db()
        .faces()
        .flat_map(|f| f.families.iter().map(|(n, _)| n.to_lowercase()).collect::<Vec<_>>())
        .collect()
}

impl TextSystem {
    /// Web: browsers expose no system fonts to a worker, so ship a default family (Inter, SIL OFL,
    /// see `fonts/OFL.txt`) and map every generic family to it. Apps add their own with `@font-face`.
    /// Synchronous: workers have no thread spawn, and the embedded DB is already in memory.
    #[cfg(target_arch = "wasm32")]
    pub fn new() -> Self {
        let start = std::time::Instant::now();
        let mut db = fontdb::Database::new();
        db.load_font_data(include_bytes!("../fonts/Inter_400Regular.ttf").to_vec());
        db.load_font_data(include_bytes!("../fonts/Inter_700Bold.ttf").to_vec());
        db.set_sans_serif_family("Inter");
        db.set_serif_family("Inter");
        db.set_monospace_family("Inter");
        db.set_cursive_family("Inter");
        db.set_fantasy_family("Inter");
        FONT_DB_CACHE_HIT.with(|c| c.set(false));
        FONT_DB_LOAD_NANOS.with(|c| c.set(start.elapsed().as_nanos() as u64));
        let fonts = FontSystem::new_with_locale_and_db("en-US".to_string(), db);
        let installed = build_installed(&fonts);
        TextSystem { fonts, font_state: FontState::Loaded, swash: SwashCache::new(), cache: HashMap::default(), templates: rendrix_layout::IdMap::default(), clock: 0, installed, shape_count: 0, rewrap_count: 0, cache_hits: 0, shape_nanos: 0, rewrap_nanos: 0, font_revision: 1, given: ShapedText::default() }
    }

    /// Native: the font database loads on a background thread (disk cache hit or full
    /// system scan), overlapping DOM parse + JS evaluation on the startup path; the first
    /// font use joins it. A cache miss still pays the full scan once and populates the
    /// cache, exactly as before — the scan just happens while the rest of startup runs.
    /// `fontdb::Database` is plain data and crosses threads; `FontSystem` itself is not
    /// `Send`, so it is (re)built on the owning thread from the loaded database.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new() -> Self {
        Self::with_font_cache(font_cache_location())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn with_font_cache(cache: Option<std::path::PathBuf>) -> Self {
        let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("rendrix-fontdb".into())
            .spawn(move || {
                let load = load_font_db(&locale, cache.as_deref());
                // A dropped receiver just means the TextSystem went away; the load is moot.
                let _ = tx.send(load);
            })
            .expect("font DB loader thread");
        // A placeholder font system: cheap to build (empty database), replaced by
        // `ensure_loaded` before anything can consume it.
        let fonts = FontSystem::new_with_locale_and_db(sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string()), fontdb::Database::new());
        TextSystem { fonts, font_state: FontState::Loading(rx), swash: SwashCache::new(), cache: HashMap::default(), templates: rendrix_layout::IdMap::default(), clock: 0, installed: HashSet::new(), shape_count: 0, rewrap_count: 0, cache_hits: 0, shape_nanos: 0, rewrap_nanos: 0, font_revision: 1, given: ShapedText::default() }
    }

    /// Block until the background font-DB load (if any) finished and install the result.
    /// Idempotent; every `fonts`/`installed` consumer calls it first.
    fn ensure_loaded(&mut self) {
        let state = std::mem::replace(&mut self.font_state, FontState::Loaded);
        let FontState::Loading(rx) = state else { return };
        let load = match rx.recv() {
            Ok(load) => load,
            Err(_) => {
                // The loader thread died (never expected). Fall back to a synchronous
                // load so a font-DB failure can never take the engine down.
                let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string());
                load_font_db(&locale, font_cache_location().as_deref())
            }
        };
        self.fonts = FontSystem::new_with_locale_and_db(load.locale, load.db);
        self.installed = build_installed(&self.fonts);
        FONT_DB_LOAD_NANOS.with(|c| c.set(load.elapsed_nanos));
        FONT_DB_CACHE_HIT.with(|c| c.set(load.cache_hit));
    }

    /// Font access for same-crate tests/tools; loads the DB first.
    pub fn fonts(&mut self) -> &mut FontSystem {
        self.ensure_loaded();
        &mut self.fonts
    }

    /// Changes whenever fonts are added.
    pub fn font_revision(&self) -> u64 {
        self.font_revision
    }

    /// These fonts, for a text system on another thread.
    pub fn font_seed(&mut self) -> FontSeed {
        self.ensure_loaded();
        FontSeed { locale: self.fonts.locale().to_string(), db: self.fonts.db().clone(), installed: self.installed.clone() }
    }

    /// Use the fonts of another system from now on. Font ids, and with them every glyph key,
    /// mean the same in both.
    pub fn use_fonts(&mut self, seed: FontSeed) {
        self.font_state = FontState::Loaded;
        self.fonts = FontSystem::new_with_locale_and_db(seed.locale, seed.db);
        self.installed = seed.installed;
        self.cache.clear();
        self.templates.clear();
        self.font_revision += 1;
    }

    /// A system with the fonts of another one.
    pub fn from_seed(seed: FontSeed) -> TextSystem {
        let fonts = FontSystem::new_with_locale_and_db(seed.locale, seed.db);
        TextSystem { fonts, font_state: FontState::Loaded, swash: SwashCache::new(), cache: HashMap::default(), templates: rendrix_layout::IdMap::default(), clock: 0, installed: seed.installed, shape_count: 0, rewrap_count: 0, cache_hits: 0, shape_nanos: 0, rewrap_nanos: 0, font_revision: 1, given: ShapedText::default() }
    }

    /// Everything `list` needs shaped, so that it can be drawn with another text system. Layout
    /// left all of it in the cache.
    pub fn shape_list(&mut self, list: &crate::DisplayList) -> ShapedText {
        let mut out = HashMap::new();
        for i in &list.items {
            if let crate::Item::Text(t) = i {
                let key = (Arc::as_ptr(&t.content) as usize, t.width.to_bits());
                if let std::collections::hash_map::Entry::Vacant(e) = out.entry(key) {
                    e.insert(self.paragraph(&t.content, Some(t.width)));
                }
            }
        }
        ShapedText(out)
    }

    /// Use `text` for the list it was shaped for, as long as that list is alive: contents are told
    /// apart by address. Anything missing from it is shaped here.
    pub fn give(&mut self, text: ShapedText) {
        self.given = text;
    }

    /// Number of paragraphs currently cached.
    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    /// Hit rate over `paragraph()` lookups (`hits / (hits + shapes + rewraps)`).
    pub fn hit_rate(&self) -> f64 {
        let total = self.cache_hits + self.shape_count + self.rewrap_count;
        if total == 0 {
            1.0
        } else {
            self.cache_hits as f64 / total as f64
        }
    }

    /// Register an `@font-face` font. Besides the font's own internal family name, each face is
    /// also registered under the CSS `family` (so `font-family: "Brand"` finds a file whose
    /// internal name differs) with the rule's `font-weight` / `font-style` descriptors, which is
    /// what CSS font matching uses.
    pub fn load_font_face(&mut self, data: Vec<u8>, family: &str, weight: Option<u16>, italic: bool) {
        self.ensure_loaded();
        let db = self.fonts.db_mut();
        let ids = db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(crate::webfont::decode(data))));
        for id in ids {
            let Some(info) = db.face(id).cloned() else { continue };
            let same_family = info.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(family));
            let same_weight = weight.is_none_or(|w| info.weight.0 == w);
            let same_style = !italic || info.style != fontdb::Style::Normal;
            if same_family && same_weight && same_style {
                continue;
            }
            let mut alias = info;
            alias.families = vec![(family.to_string(), fontdb::Language::English_UnitedStates)];
            if let Some(w) = weight {
                alias.weight = fontdb::Weight(w);
            }
            if italic {
                alias.style = fontdb::Style::Italic;
            }
            db.push_face_info(alias);
        }
        self.installed = build_installed(&self.fonts);
        self.cache.clear();
        self.templates.clear();
        self.font_revision += 1;
    }

    /// Register an application font (TTF/OTF/TTC, or WOFF/WOFF2 which are unpacked to SFNT first).
    pub fn load_font(&mut self, data: Vec<u8>) {
        self.ensure_loaded();
        self.fonts.db_mut().load_font_data(crate::webfont::decode(data));
        self.installed = build_installed(&self.fonts);
        self.cache.clear();
        // New binary fonts can change every glyph: old templates are stale.
        self.templates.clear();
        self.font_revision += 1;
    }
}

/// The text a run shapes: `text-transform` applied, soft hyphens dropped under `hyphens: none`.
fn run_text(r: &rendrix_layout::InlineRun) -> String {
    if r.is_break {
        "\n".to_string()
    } else if r.style.hyphens == rendrix_css::Hyphens::None && r.text.contains('\u{ad}') {
        transform_text(&r.text.replace('\u{ad}', ""), r.style.text_transform)
    } else {
        transform_text(&r.text, r.style.text_transform)
    }
}

fn transform_text(s: &str, t: TextTransform) -> String {
    match t {
        TextTransform::None => s.to_string(),
        TextTransform::Uppercase => s.to_uppercase(),
        TextTransform::Lowercase => s.to_lowercase(),
        TextTransform::Capitalize => {
            let mut out = String::with_capacity(s.len());
            let mut start = true;
            for c in s.chars() {
                if start && c.is_alphabetic() {
                    out.extend(c.to_uppercase());
                    start = false;
                } else {
                    out.push(c);
                    start = c.is_whitespace();
                }
            }
            out
        }
    }
}

/// The concatenated (transformed) text of a content. Deterministic in `content`, so the
/// full-shape and rewrap paths derive the identical string.
fn content_text(content: &InlineContent) -> String {
    content
        .runs
        .iter()
        .map(run_text)
        .collect()
}

/// Caret `(x, top, height)` for a byte offset in a float-wrapped paragraph.
fn caret_in_glyphs(p: &Paragraph, byte: usize, fallback_h: f32) -> (f32, f32, f32) {
    let mut best: Option<(f32, f32, f32)> = None;
    for g in &p.glyphs {
        if g.glyph.start <= byte && byte <= g.glyph.end {
            let (top, height) = line_box(p, g.line_y, fallback_h);
            let x = if byte >= g.glyph.end { g.glyph.x + g.glyph.w } else { g.glyph.x };
            best = Some((x, top, height));
            if byte < g.glyph.end {
                break;
            }
        }
    }
    best.unwrap_or_else(|| (0.0, 0.0, fallback_h))
}

/// Line box `(top, height)` for a baseline y, from the segments shaped on that line.
fn line_box(p: &Paragraph, line_y: f32, fallback_h: f32) -> (f32, f32) {
    p.segments
        .iter()
        .find(|s| (s.line_y - line_y).abs() < 0.01)
        .map(|s| (s.line_top, s.line_height))
        .unwrap_or((line_y, fallback_h))
}

/// Byte offset nearest a point in a float-wrapped paragraph.
fn hit_glyphs(p: &Paragraph, x: f32, y: f32) -> usize {
    let mut first = usize::MAX;
    let mut last = 0usize;
    for g in &p.glyphs {
        let (top, height) = line_box(p, g.line_y, 0.0);
        if y >= top && y < top + height {
            first = first.min(g.glyph.start);
            last = last.max(g.glyph.end);
            if x < g.glyph.x + g.glyph.w / 2.0 {
                return g.glyph.start;
            }
        } else if y < top && first != usize::MAX {
            return first;
        }
    }
    if first == usize::MAX {
        if y < 0.0 {
            0
        } else {
            p.text.len()
        }
    } else if x >= 0.0 {
        last
    } else {
        first
    }
}

/// Selection rectangles `(x, top, w, height)` for a byte range in a float-wrapped paragraph.
fn selection_rects_glyphs(p: &Paragraph, start: usize, end: usize) -> Vec<[f32; 4]> {
    let mut out: Vec<[f32; 4]> = Vec::new();
    for line in float_lines(p) {
        let (mut x0, mut x1): (Option<f32>, f32) = (None, 0.0);
        for g in &p.glyphs[line.first..] {
            if g.line_y != line.line_y {
                break;
            }
            let (gs, ge) = (g.glyph.start, g.glyph.end);
            if ge > start && gs < end {
                x0.get_or_insert(g.glyph.x);
                x1 = g.glyph.x + g.glyph.w;
            }
        }
        if let Some(x0) = x0 {
            if x1 > x0 {
                out.push([x0, line.top, x1 - x0, line.height]);
            }
        }
    }
    out
}

/// One visual line of a shaped paragraph, in paragraph-local coordinates.
struct FloatLine {
    /// Index of the line's first glyph.
    first: usize,
    /// Baseline y of the line.
    line_y: f32,
    top: f32,
    height: f32,
}

/// Group a paragraph's glyphs into visual lines (glyphs are emitted line by line), taking the
/// line box from the first segment on each line.
fn float_lines(p: &Paragraph) -> Vec<FloatLine> {
    let mut lines: Vec<FloatLine> = Vec::new();
    for (i, g) in p.glyphs.iter().enumerate() {
        match lines.last() {
            Some(l) if (l.line_y - g.line_y).abs() < 0.01 => {}
            _ => lines.push(FloatLine { first: i, line_y: g.line_y, top: g.line_y, height: 0.0 }),
        }
    }
    let mut seen = 0usize;
    for s in &p.segments {
        if seen >= lines.len() {
            break;
        }
        if (lines[seen].line_y - s.line_y).abs() < 0.01 {
            lines[seen].top = s.line_top;
            lines[seen].height = s.line_height;
            seen += 1;
            while seen < lines.len() && (lines[seen].line_y - s.line_y).abs() < 0.01 {
                // A line with several runs: only the first sets its box.
                seen += 1;
            }
        }
    }
    lines
}

/// The content from `offset` bytes into its text, without any float profile. Line boundaries are
/// byte boundaries of the run text, so slicing runs there never splits a character.
fn slice_content(content: &InlineContent, offset: usize) -> InlineContent {
    let mut runs = Vec::new();
    let mut seen = 0usize;
    for r in &content.runs {
        let len = if r.is_break { 1 } else { r.text.len() };
        if seen + len <= offset {
            seen += len;
            continue;
        }
        if seen >= offset {
            runs.push(r.clone());
        } else {
            let cut = offset - seen;
            runs.push(InlineRun { text: r.text[cut..].to_string(), style: r.style.clone(), node: r.node, is_break: false });
        }
        seen += len;
    }
    InlineContent::new(runs, content.container.clone())
}

/// Map a CSS font-family list onto a cosmic-text family, given the set of family names
/// installed in the font DB. Free-standing so worker threads (no `TextSystem`) resolve
/// families identically to the owning thread.
fn resolve_family_with<'a>(installed: &HashSet<String>, list: &'a [String]) -> Family<'a> {
    for name in list {
        match name.to_ascii_lowercase().as_str() {
            "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "blinkmacsystemfont" => return Family::SansSerif,
            "serif" | "ui-serif" => return Family::Serif,
            "monospace" | "ui-monospace" => return Family::Monospace,
            "cursive" => return Family::Cursive,
            "fantasy" => return Family::Fantasy,
            other => {
                if installed.contains(other) {
                    return Family::Name(name.as_str());
                }
            }
        }
    }
    Family::SansSerif
}

/// Wrap mode a content shapes with (from `white-space` / `word-break`).
fn content_wrap(content: &InlineContent) -> (bool, Wrap) {
    let c = &content.container;
    let nowrap = matches!(c.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre);
    // `word-break` selects how cosmic-text may break within a word:
    //   normal    -> word boundaries, falling back to glyph breaks (CJK, long words)
    //   break-all -> any glyph may start a line, even for Latin scripts
    //   keep-all  -> never break inside a word (CJK runs stay intact)
    let wrap = if nowrap {
        Wrap::None
    } else {
        match c.word_break {
            WordBreak::BreakAll => Wrap::Glyph,
            WordBreak::KeepAll => Wrap::Word,
            WordBreak::Normal => Wrap::WordOrGlyph,
        }
    };
    (nowrap, wrap)
}

/// Axis values for a run: `font-variation-settings`, plus `wght` from `font-weight` so a
/// variable font draws at the weight asked for rather than at its default instance. Fonts
/// without those axes ignore them.
fn variation_flags_for(s: &rendrix_css::ComputedStyle) -> cosmic_text::CacheKeyFlags {
    let mut v: Vec<([u8; 4], f32)> = s.font_variations.clone();
    if s.font_weight != 400 && !v.iter().any(|(t, _)| t == b"wght") {
        v.push((*b"wght", f32::from(s.font_weight)));
    }
    v.sort_by(|a, b| a.0.cmp(&b.0));
    cosmic_text::variation_flags(&v)
}

/// Full rustybuzz shape of `content` at `width`. The expensive path, taken once per
/// content; the result doubles as the rewrap template for every other width.
fn shape_paragraph(fonts: &mut FontSystem, installed: &HashSet<String>, content: &InlineContent, width: Option<f32>) -> Paragraph {
    let c = &content.container;
    let metrics = Metrics::new(c.font_size.max(1.0), c.line_height.resolve(c.font_size).max(1.0));
    let mut buffer = Buffer::new(fonts, metrics);
    let (nowrap, wrap) = content_wrap(content);
    buffer.set_wrap(fonts, wrap);
    buffer.set_size(fonts, if nowrap { None } else { width }, None);

    // Keep owned strings alive for the span borrow.
    let texts: Vec<String> = content
        .runs
        .iter()
        .map(run_text)
        .collect();
    let families: Vec<Family> = content.runs.iter().map(|r| resolve_family_with(installed, &r.style.font_family)).collect();
    let spans: Vec<(&str, Attrs)> = content
        .runs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let s = &r.style;
            let mut a = Attrs::new()
                .family(families[i])
                .weight(Weight(s.font_weight))
                .style(match s.font_style {
                    FontStyle::Normal => Style::Normal,
                    FontStyle::Italic => Style::Italic,
                    FontStyle::Oblique => Style::Oblique,
                })
                .metadata(i)
                .metrics(Metrics::new(s.font_size.max(1.0), s.line_height.resolve(s.font_size).max(1.0)));
            if s.letter_spacing != 0.0 {
                a = a.letter_spacing(s.letter_spacing / s.font_size.max(1.0));
            }
            if !s.font_features.is_empty() {
                let mut f = cosmic_text::FontFeatures::new();
                for (tag, v) in s.font_features.all() {
                    f.set(cosmic_text::FeatureTag::new(tag), *v);
                }
                a = a.font_features(f);
            }
            a = a.cache_key_flags(variation_flags_for(s));
            (texts[i].as_str(), a)
        })
        .collect();
    let align = match c.text_align {
        TextAlign::Left | TextAlign::Start => Align::Left,
        TextAlign::Right | TextAlign::End => Align::Right,
        TextAlign::Center => Align::Center,
        TextAlign::Justify => Align::Justified,
    };
    let default_attrs = Attrs::new();
    buffer.set_rich_text(fonts, spans, &default_attrs, Shaping::Advanced, Some(align));
    buffer.shape_until_scroll(fonts, false);
    finish_paragraph(buffer, &texts.concat(), width)
}

/// Re-wrap an already-shaped template buffer at another width. The clone carries the
/// cached `ShapeLine` (the rustybuzz output), so `set_size` re-runs only cosmic-text's
/// wrapping over the same glyphs — producing exactly what `shape_paragraph` would.
fn rewrap_paragraph(template: &Buffer, fonts: &mut FontSystem, content: &InlineContent, width: Option<f32>) -> Paragraph {
    let mut buffer = template.clone();
    let (nowrap, _wrap) = content_wrap(content);
    // `set_size` triggers relayout + shaping (a no-op over the cached `ShapeLine`).
    buffer.set_size(fonts, if nowrap { None } else { width }, None);
    buffer.shape_until_scroll(fonts, false);
    finish_paragraph(buffer, &content_text(content), width)
}

/// Shared post-processing: walk the laid-out buffer into the engine's paragraph
/// representation. Identical for the full-shape and rewrap paths, which is what makes
/// the two measurement-identical.
fn finish_paragraph(buffer: Buffer, text: &str, width: Option<f32>) -> Paragraph {
    let mut line_starts = vec![0usize];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(i + 1);
        }
    }
    let mut glyphs = Vec::new();
    let mut segments: Vec<Segment> = Vec::new();
    let mut max_w = 0.0f32;
    let mut height = 0.0f32;
    let mut line_count = 0usize;
    for run in buffer.layout_runs() {
        line_count += 1;
        max_w = max_w.max(run.line_w);
        height = height.max(run.line_top + run.line_height);
        let mut cur: Option<Segment> = None;
        for g in run.glyphs {
            let seg_run = g.metadata;
            match &mut cur {
                Some(s) if s.run == seg_run => {
                    s.w = (g.x + g.w) - s.x;
                }
                _ => {
                    if let Some(s) = cur.take() {
                        segments.push(s);
                    }
                    cur = Some(Segment { run: seg_run, x: g.x, w: g.w, line_y: run.line_y, line_top: run.line_top, line_height: run.line_height });
                }
            }
            glyphs.push(GlyphInfo { glyph: g.clone(), line_y: run.line_y, run: seg_run });
        }
        if let Some(s) = cur.take() {
            segments.push(s);
        }
    }
    // Empty content has no height; an explicit trailing newline still occupies a line.
    Paragraph { width: max_w, height, line_count, glyphs, segments, text: text.to_string(), buffer: Some(buffer), float_wrapped: false, line_starts, wrap: width }
}

/// Width of the widest unbreakable piece of a paragraph: runs of glyphs between spaces, with
/// a break allowed after a hyphen and around CJK characters.
fn longest_word(p: &Paragraph) -> f32 {
    let cjk = |c: char| matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F);
    let (mut best, mut start, mut prev_line) = (0.0f32, None::<f32>, f32::NAN);
    let mut end = 0.0f32;
    for g in &p.glyphs {
        let text = p.text.get(g.glyph.start..g.glyph.end).unwrap_or("");
        let space = !text.is_empty() && text.chars().all(char::is_whitespace);
        let ideograph = text.chars().any(cjk);
        if g.line_y != prev_line || space || ideograph {
            if let Some(s) = start.take() {
                best = best.max(end - s);
            }
            prev_line = g.line_y;
        }
        if space {
            continue;
        }
        if start.is_none() {
            start = Some(g.glyph.x);
        }
        end = g.glyph.x + g.glyph.w;
        if ideograph || text.ends_with('-') {
            best = best.max(end - start.take().unwrap_or(end));
        }
    }
    if let Some(s) = start {
        best = best.max(end - s);
    }
    best
}

/// Words on the last visual line (for `text-wrap: pretty`).
fn last_line_words(p: &Paragraph) -> usize {
    let Some(last_y) = p.glyphs.last().map(|g| g.line_y) else { return 0 };
    let mut on_line = p.glyphs.iter().filter(|g| g.line_y == last_y);
    let Some(first) = on_line.next() else { return 0 };
    let end = on_line.last().unwrap_or(first).glyph.end;
    let (a, b) = (first.glyph.start.min(end), end.min(p.text.len()));
    p.text.get(a..b).map(|t| t.split_whitespace().count()).unwrap_or(0)
}

/// A copy of `p` moved right by `dx`. Caret, hit testing and selection answer from the
/// glyphs (as for float-wrapped text), which carry the shift.
fn shifted(p: &Paragraph, dx: f32) -> Paragraph {
    let glyphs = p.glyphs.iter().map(|g| {
        let mut glyph = g.glyph.clone();
        glyph.x += dx;
        GlyphInfo { glyph, line_y: g.line_y, run: g.run }
    }).collect();
    let segments = p.segments.iter().map(|s| Segment { x: s.x + dx, ..*s }).collect();
    Paragraph {
        width: p.width,
        height: p.height,
        line_count: p.line_count,
        glyphs,
        segments,
        text: p.text.clone(),
        buffer: p.buffer.clone(),
        float_wrapped: true,
        line_starts: p.line_starts.clone(),
        wrap: p.wrap,
    }
}

impl TextSystem {

    /// Build the paragraph for `(content, width)`, full-shaping at most once per content.
    ///
    /// The first build for a content runs the real rustybuzz pipeline and registers the
    /// result as that content's *template*. Every later width for the same content clones
    /// the template's [`Buffer`] and re-wraps it: cosmic-text keeps the shaped
    /// `ShapeLine` inside a cloned `BufferLine`, and `set_size` only invalidates the
    /// (cheap) wrapping, so the rewrap is bit-for-bit what a fresh full shape would have
    /// produced — pinned by the `rewrap_is_measurement_identical` test — at a fraction of
    /// the cost. `shape_count` counts full shapes; `rewrap_count` counts clone+rewraps.
    fn build(&mut self, content: &InlineContent, width: Option<f32>) -> Arc<Paragraph> {
        self.ensure_loaded();
        if let (Some(width), Some(wrap)) = (width, content.float_wrap.as_deref()) {
            // Byte offsets from shaping only map back onto the runs while no `text-transform`
            // rewrites the text, so transformed text simply does not wrap around floats.
            if !wrap.bands.is_empty() && content.runs.iter().all(|r| matches!(r.style.text_transform, TextTransform::None)) {
                return self.build_wrapped(content, width, wrap);
            }
        }
        let key = content.key();
        if let Some(t) = self.templates.get_mut(&key) {
            self.clock = self.clock.wrapping_add(1);
            t.last_used = self.clock;
            if let Some(template) = t.para.buffer.as_ref() {
                let t0 = std::time::Instant::now();
                let para = Arc::new(rewrap_paragraph(template, &mut self.fonts, content, width));
                self.rewrap_count += 1;
                self.rewrap_nanos += t0.elapsed().as_nanos() as u64;
                return para;
            }
        }
        let t0 = std::time::Instant::now();
        let para = Arc::new(shape_paragraph(&mut self.fonts, &self.installed, content, width));
        self.shape_count += 1;
        self.shape_nanos += t0.elapsed().as_nanos() as u64;
        // LRU-bounded: same cap as the paragraph cache, so the template set (which pins
        // its paragraphs' shaped buffers) can never grow unbounded.
        if self.templates.len() >= PARA_CACHE_CAP {
            if let Some(victim) = self.templates.iter().min_by_key(|(_, e)| e.last_used).map(|(k, _)| *k) {
                self.templates.remove(&victim);
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.templates.insert(key, TemplateEntry { para: para.clone(), last_used: self.clock });
        para
    }

    /// Shape a batch of `(content, width)` pairs into the paragraph cache *before* the first frame.
    ///
    /// This is the safe lever for moving cold-start shaping off the critical first-frame path: an app
    /// that knows its initial content (e.g. a static first screen, or a list built by a loading script)
    /// can call this during a loading phase, then the first frame's `measure`/paint calls are cache
    /// hits. Each item goes through [`TextSystem::paragraph`], so prewarmed entries are exactly the
    /// ones on-demand shaping would have produced — no separate code path, hence no identity risk.
    ///
    /// Intentionally opt-in: the engine cannot know future content, and forcing a prewarm by walking
    /// the DOM would only move the work into a different bucket of the same startup number. Callers
    /// with a genuine idle window should use it; everyone else pays nothing.
    pub fn prewarm<'a>(&mut self, items: impl IntoIterator<Item = (&'a InlineContent, Option<f32>)>) {
        for (content, width) in items {
            let _ = self.paragraph(content, width);
        }
    }

    /// Shape contents that layout is about to measure, on up to `threads` threads.
    ///
    /// Layout measures every text block at min-content *and* max-content, so once the box tree
    /// exists almost all of its shaping is known. Each thread shapes with its own `FontSystem`,
    /// made from a clone of this system's font database (same database and shaper, so the same
    /// glyphs). A content is shaped once without a width, which doubles as its rewrap template,
    /// and re-wrapped at min-content from that. Results go into the cache under the keys
    /// [`paragraph`](Self::paragraph) uses, so layout finds them instead of shaping. Below
    /// [`PREWARM_PARALLEL_MIN`] fresh contents, or with one thread, this does nothing: shaping on
    /// demand is cheaper.
    pub fn prewarm_parallel(&mut self, contents: &[Arc<InlineContent>], threads: usize) {
        if contents.len() < PREWARM_PARALLEL_MIN || threads < 2 {
            return;
        }
        // Dedup by content key; skip anything already shaped (its template exists).
        let mut seen = std::collections::HashSet::new();
        let mut fresh: Vec<&Arc<InlineContent>> = contents.iter().filter(|c| !self.templates.contains_key(&c.key()) && seen.insert(c.key())).collect();
        if fresh.len() < PREWARM_PARALLEL_MIN {
            return;
        }
        // More than the caches hold would evict its own beginning.
        fresh.truncate(PARA_CACHE_CAP / 2);
        self.ensure_loaded();
        let (db, installed) = (self.fonts.db(), &self.installed);
        let locale = self.fonts.locale();
        // Font systems not in use: a thread takes one per piece and makes one only when none is free.
        let spare: std::sync::Mutex<Vec<FontSystem>> = Default::default();
        let pieces = (threads * 4).min(fresh.len().div_ceil(PREWARM_PARALLEL_MIN / 2));
        let size = fresh.len().div_ceil(pieces);
        let built = rendrix_sched::pool().map(fresh.len().div_ceil(size), 1, threads, |i| {
            let free = spare.lock().unwrap_or_else(|e| e.into_inner()).pop();
            let mut fonts = free.unwrap_or_else(|| FontSystem::new_with_locale_and_db(locale.to_string(), db.clone()));
            let mut out = Vec::with_capacity(size);
            let (mut shape_ns, mut rewrap_ns) = (0u64, 0u64);
            for content in fresh.iter().skip(i * size).take(size) {
                let t0 = web_time::Instant::now();
                let natural = shape_paragraph(&mut fonts, installed, content, None);
                shape_ns += t0.elapsed().as_nanos() as u64;
                // `nowrap` content ignores the width, so the shape above already covers it.
                let zero = natural.buffer.as_ref().filter(|_| !content_wrap(content).0).map(|template| {
                    let t1 = web_time::Instant::now();
                    let p = rewrap_paragraph(template, &mut fonts, content, Some(0.0));
                    rewrap_ns += t1.elapsed().as_nanos() as u64;
                    p
                });
                out.push((content.key(), natural, zero));
            }
            spare.lock().unwrap_or_else(|e| e.into_inner()).push(fonts);
            (out, shape_ns, rewrap_ns)
        });
        for (part, shape_ns, rewrap_ns) in built {
            self.shape_nanos += shape_ns;
            self.rewrap_nanos += rewrap_ns;
            for (key, natural, zero) in part {
                self.shape_count += 1;
                self.rewrap_count += usize::from(zero.is_some());
                self.insert_prewarmed(key, natural, zero);
            }
        }
    }

    /// Cache a worker-built paragraph pair under the exact keys the on-demand path uses
    /// (None → width_bits 0, Some(0.0) → width_bits 1), registering the unconstrained
    /// paragraph as the content's rewrap template. Mirrors `paragraph`'s miss path,
    /// including LRU eviction, so prewarmed and on-demand entries are indistinguishable.
    fn insert_prewarmed(&mut self, key: u64, natural: Paragraph, zero: Option<Paragraph>) {
        let natural = Arc::new(natural);
        self.clock = self.clock.wrapping_add(1);
        self.insert_bounded(ParaKey { content: key, width_bits: 0 }, natural.clone(), self.clock);
        if let Some(zero) = zero {
            self.clock = self.clock.wrapping_add(1);
            self.insert_bounded(ParaKey { content: key, width_bits: width_bits(0.0) }, Arc::new(zero), self.clock);
        }
        if self.templates.len() >= PARA_CACHE_CAP {
            if let Some(victim) = self.templates.iter().min_by_key(|(_, e)| e.last_used).map(|(k, _)| *k) {
                self.templates.remove(&victim);
            }
        }
        self.clock = self.clock.wrapping_add(1);
        self.templates.insert(key, TemplateEntry { para: natural, last_used: self.clock });
    }

    /// Insert with the same LRU bound as `paragraph`'s miss path.
    fn insert_bounded(&mut self, key: ParaKey, para: Arc<Paragraph>, last_used: u64) {
        if self.cache.len() >= PARA_CACHE_CAP && !self.cache.contains_key(&key) {
            if let Some(victim) = self.cache.iter().min_by_key(|(_, e)| e.last_used).map(|(k, _)| *k) {
                self.cache.remove(&victim);
            }
        }
        self.cache.insert(key, CacheEntry { para, last_used });
    }

    pub fn paragraph(&mut self, content: &InlineContent, width: Option<f32>) -> Arc<Paragraph> {
        if let Some(p) = width.filter(|_| !self.given.is_empty()).and_then(|w| self.given.0.get(&(content as *const InlineContent as usize, w.to_bits()))) {
            return p.clone();
        }
        if let (Some(w), TextWrapStyle::Balance | TextWrapStyle::Pretty) = (width, content.container.text_wrap_style) {
            let wraps = !matches!(content.container.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre);
            if wraps && content.float_wrap.as_deref().is_none_or(|f| f.bands.is_empty()) && !content.container.writing_mode.is_vertical() {
                return self.paragraph_styled_wrap(content, w);
            }
        }
        self.paragraph_at(content, width)
    }

    /// `text-wrap: balance | pretty`. Both re-wrap the shaped text at a narrower width that keeps
    /// the line count: `balance` at the narrowest such width (lines of near-equal length, up
    /// to 10 lines), `pretty` at the widest one that leaves at least two words on the last
    /// line. Lines stay aligned within the full width. The result is cached under the
    /// requested width, so layout and paint see the same lines.
    fn paragraph_styled_wrap(&mut self, content: &InlineContent, w: f32) -> Arc<Paragraph> {
        const SALT: u64 = 0x6261_6c61_6e63_6521;
        let qw = quantize_width(w);
        let key = ParaKey { content: content.key() ^ SALT, width_bits: width_bits(qw) };
        if let Some(e) = self.cache.get_mut(&key) {
            self.clock = self.clock.wrapping_add(1);
            e.last_used = self.clock;
            self.cache_hits += 1;
            return e.para.clone();
        }
        let base = self.paragraph_at(content, Some(qw));
        let n = base.line_count;
        let chosen = if n < 2 {
            None
        } else if content.container.text_wrap_style == TextWrapStyle::Balance {
            (n <= 10).then(|| {
                let (mut lo, mut hi) = ((base.width / n as f32).floor(), qw);
                while hi - lo > 1.0 {
                    let mid = (lo + hi) / 2.0;
                    if self.paragraph_at(content, Some(mid)).line_count <= n { hi = mid } else { lo = mid }
                }
                hi
            })
        } else if last_line_words(&base) < 2 {
            let mut found = None;
            // About a dozen probes between the full width and three quarters of it.
            let step = (qw * 0.02).max(2.0);
            let mut t = qw - step;
            while t >= qw * 0.75 {
                let p = self.paragraph_at(content, Some(t));
                if p.line_count > n {
                    break;
                }
                if last_line_words(&p) >= 2 {
                    found = Some(t);
                    break;
                }
                t -= step;
            }
            found
        } else {
            None
        };
        let para = match chosen {
            Some(narrow) if quantize_width(narrow) < qw => {
                let p = self.paragraph_at(content, Some(narrow));
                let wq = quantize_width(narrow);
                let shift = match content.container.text_align {
                    TextAlign::Center => (qw - wq) / 2.0,
                    TextAlign::Right | TextAlign::End => qw - wq,
                    _ => 0.0,
                };
                if shift > 0.0 { Arc::new(shifted(&p, shift)) } else { p }
            }
            _ => base,
        };
        self.clock = self.clock.wrapping_add(1);
        self.cache.insert(key, CacheEntry { para: para.clone(), last_used: self.clock });
        para
    }

    fn paragraph_at(&mut self, content: &InlineContent, width: Option<f32>) -> Arc<Paragraph> {
        // `build()` ignores the width for nowrap/pre content (Wrap::None plus an
        // unconstrained size), so every width yields the same paragraph. Normalize
        // before keying so layout's min-content (Some(0)), max-content (None) and
        // definite-width passes share one shaping instead of three.
        let width = if matches!(content.container.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre) {
            None
        } else {
            width
        };
        // When the text fits on one line and is left-aligned, the unconstrained layout is identical at
        // any wider width: share it instead of shaping again.
        if let (Some(w), None) = (width, content.float_wrap.as_deref().filter(|w| !w.bands.is_empty())) {
            if matches!(content.container.text_align, TextAlign::Left | TextAlign::Start) {
                let natural = self.paragraph_at(content, None);
                if natural.width <= w && natural.line_count <= 1 {
                    return natural;
                }
            }
        }
        // Coarse width key: resize/scroll drags sweep many nearby widths, and shaping
        // at the bucket floor keeps every width in the bucket sharing one paragraph
        // that provably fits (constraint ≤ requested width).
        let qw = width.map(quantize_width);
        let key = ParaKey { content: content.key(), width_bits: qw.map(width_bits).unwrap_or(0) };
        if let Some(e) = self.cache.get_mut(&key) {
            self.clock = self.clock.wrapping_add(1);
            e.last_used = self.clock;
            self.cache_hits += 1;
            return e.para.clone();
        }
        if self.cache.len() >= PARA_CACHE_CAP {
            // Least-recently-used eviction of a single entry: the hot set survives a
            // shaping storm instead of being dropped by a full clear.
            if let Some(victim) = self.cache.iter().min_by_key(|(_, e)| e.last_used).map(|(k, _)| *k) {
                self.cache.remove(&victim);
            }
        }
        let p = self.build(content, qw);
        self.clock = self.clock.wrapping_add(1);
        self.cache.insert(key, CacheEntry { para: p.clone(), last_used: self.clock });
        p
    }

    /// Build a paragraph whose lines flow around floats.
    ///
    /// Each step shapes the remaining text at the width the current float band leaves free, keeps
    /// the lines that fit inside that band, and continues below it: exactly how a browser places
    /// line boxes next to a float. Slices are cut on visual-line boundaries, and the composite
    /// carries per-slice byte ranges so caret, hit and selection stay exact.
    fn build_wrapped(&mut self, content: &InlineContent, width: f32, wrap: &FloatWrap) -> Arc<Paragraph> {
        // Each slice must advance the byte offset (checked below).
        let text = content_text(content);
        let mut glyphs: Vec<GlyphInfo> = Vec::new();
        let mut segments: Vec<Segment> = Vec::new();
        let mut y = 0.0f32;
        let mut max_w = 0.0f32;
        let mut line_count = 0usize;
        let mut offset = 0usize;
        while offset < text.len() {
            let (left, right) = wrap.insets_at(y);
            let avail = (width - left - right).max(1.0);
            let sub = slice_content(content, offset);
            if sub.runs.is_empty() {
                break;
            }
            let p = self.paragraph(&sub, Some(avail));
            let lines = float_lines(&p);
            if lines.is_empty() {
                break;
            }
            let cutoff = wrap.bottom_at(y).map(|b| b - y).unwrap_or(f32::INFINITY);
            let kept = lines.iter().take_while(|l| l.top + l.height <= cutoff + 0.01).count().max(1).min(lines.len());
            let last = kept == lines.len();
            let cut_y = if last { p.height } else { lines[kept].top };
            let cut_baseline = if last { f32::INFINITY } else { lines[kept].line_y };
            let end = if last { text.len() } else { offset + p.glyphs[lines[kept].first].glyph.start };

            for g in &p.glyphs {
                if g.line_y >= cut_baseline {
                    break;
                }
                let mut glyph = g.glyph.clone();
                glyph.x += left;
                glyph.y += y;
                // Byte offsets become absolute in the full text, so positional queries never
                // need to know which slice a glyph came from.
                glyph.start += offset;
                glyph.end += offset;
                max_w = max_w.max(glyph.x + glyph.w);
                glyphs.push(GlyphInfo { glyph, line_y: g.line_y + y, run: g.run });
            }
            for s in &p.segments {
                if s.line_y >= cut_baseline {
                    break;
                }
                segments.push(Segment { x: s.x + left, line_y: s.line_y + y, line_top: s.line_top + y, line_height: s.line_height, run: s.run, w: s.w });
            }
            line_count += kept;
            y += cut_y;
            if last || end <= offset {
                break;
            }
            offset = end;
        }
        // The composite's buffer only carries the text for machinery that expects one; all
        // positional queries go through `chunks`.
        let carrier = shape_paragraph(&mut self.fonts, &self.installed, &slice_content(content, 0), None);
        Arc::new(Paragraph { width: max_w, height: y, line_count, glyphs, segments, text, buffer: carrier.buffer, float_wrapped: true, line_starts: carrier.line_starts, wrap: Some(width) })
    }

    /// Caret position (x, top y, height) for a byte offset into the concatenated text.
    pub fn caret(&mut self, content: &InlineContent, width: Option<f32>, byte: usize) -> (f32, f32, f32) {
        let p = self.paragraph(content, width);
        let fallback_h = content.container.line_height.resolve(content.container.font_size);
        self.caret_in(&p, byte, fallback_h)
    }

    /// [`caret`](Self::caret) against an already-resolved paragraph, so paint can
    /// reuse one `paragraph()` lookup for caret + selection + hit segments instead
    /// of re-hashing the full text per query.
    pub fn caret_in(&self, p: &Paragraph, byte: usize, fallback_h: f32) -> (f32, f32, f32) {
        let byte = byte.min(p.text.len());
        if p.float_wrapped {
            return caret_in_glyphs(p, byte, fallback_h);
        }
        let line = p.line_starts.iter().rposition(|s| *s <= byte).unwrap_or(0);
        let idx = byte - p.line_starts[line];
        let Some(buffer) = p.buffer.as_ref() else { return (0.0, 0.0, fallback_h) };
        let mut best: Option<(f32, f32, f32)> = None;
        for run in buffer.layout_runs() {
            if run.line_i != line {
                continue;
            }
            let mut x = None;
            for g in run.glyphs {
                if g.start <= idx && idx < g.end {
                    x = Some(g.x);
                    break;
                }
            }
            let x = x.unwrap_or_else(|| run.glyphs.last().map(|g| g.x + g.w).unwrap_or(0.0));
            let at_end = run.glyphs.last().is_none_or(|g| idx >= g.end);
            best = Some((x, run.line_top, run.line_height));
            if !at_end {
                break;
            }
        }
        best.unwrap_or((0.0, 0.0, fallback_h))
    }

    /// Byte offset nearest to a point inside the paragraph.
    pub fn hit(&mut self, content: &InlineContent, width: Option<f32>, x: f32, y: f32) -> usize {
        let p = self.paragraph(content, width);
        self.hit_in(&p, x, y)
    }

    /// [`hit`](Self::hit) against an already-resolved paragraph.
    pub fn hit_in(&self, p: &Paragraph, x: f32, y: f32) -> usize {
        if p.float_wrapped {
            return hit_glyphs(p, x, y);
        }
        let Some(buffer) = p.buffer.as_ref() else { return 0 };
        match buffer.hit(x, y) {
            Some(c) => p.line_starts.get(c.line).copied().unwrap_or(0) + c.index,
            None => p.text.len(),
        }
    }

    /// Selection rectangles (x, y, w, h) for the byte range, in paragraph coordinates.
    pub fn selection_rects(&mut self, content: &InlineContent, width: Option<f32>, start: usize, end: usize) -> Vec<[f32; 4]> {
        let p = self.paragraph(content, width);
        self.selection_rects_in(&p, start, end)
    }

    /// [`selection_rects`](Self::selection_rects) against an already-resolved paragraph.
    pub fn selection_rects_in(&self, p: &Paragraph, start: usize, end: usize) -> Vec<[f32; 4]> {
        let (start, end) = (start.min(end), start.max(end));
        let mut out = Vec::new();
        if p.float_wrapped {
            return selection_rects_glyphs(p, start, end);
        }
        let Some(buffer) = p.buffer.as_ref() else { return out };
        for run in buffer.layout_runs() {
            let base = p.line_starts.get(run.line_i).copied().unwrap_or(0);
            let (mut x0, mut x1): (Option<f32>, f32) = (None, 0.0);
            for g in run.glyphs {
                let (gs, ge) = (base + g.start, base + g.end);
                if ge > start && gs < end {
                    x0.get_or_insert(g.x);
                    x1 = g.x + g.w;
                }
            }
            if let Some(x0) = x0 {
                out.push([x0, run.line_top, x1 - x0, run.line_height]);
            }
        }
        out
    }

    /// Rasterize a glyph at its cache key's size. `None` for blank glyphs (spaces).
    pub fn raster(&mut self, key: CacheKey) -> Option<Raster> {
        self.ensure_loaded();
        let img = self.swash.get_image(&mut self.fonts, key).as_ref()?;
        let (w, h) = (img.placement.width, img.placement.height);
        if w == 0 || h == 0 {
            return None;
        }
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        let is_color = matches!(img.content, SwashContent::Color);
        match img.content {
            SwashContent::Mask => {
                for a in &img.data {
                    // Premultiplied white; tint is applied in the shader.
                    rgba.extend_from_slice(&[*a, *a, *a, *a]);
                }
            }
            SwashContent::SubpixelMask => {
                for px in img.data.chunks_exact(3) {
                    let a = ((px[0] as u32 + px[1] as u32 + px[2] as u32) / 3) as u8;
                    rgba.extend_from_slice(&[a, a, a, a]);
                }
            }
            SwashContent::Color => {
                for px in img.data.chunks_exact(4) {
                    let a = px[3] as u32;
                    rgba.extend_from_slice(&[(px[0] as u32 * a / 255) as u8, (px[1] as u32 * a / 255) as u8, (px[2] as u32 * a / 255) as u8, px[3]]);
                }
            }
        }
        Some(Raster { width: w, height: h, left: img.placement.left, top: img.placement.top, is_color, rgba })
    }
}

// ---- Font DB disk cache (R1.3 cold start) -----------------------------------------
//
// `FontSystem::new()` scans and fully parses every installed system font, which
// dominates cold start (~0.75s). The parsed metadata is small and stable, so it is
// cached on disk keyed by (OS, arch, font-backend versions, locale). A cache hit
// rebuilds the `fontdb::Database` via `push_face_info` without reading any font
// file's contents; each entry is validated against its file's size + mtime, and any
// mismatch, corruption or I/O error falls back to a full scan (never a wrong DB).
// Binary (app-loaded) fonts are not cached: they are re-registered through
// `load_font`, which clears the paragraph cache as before.
//
// Shaping stays lazy: paragraphs are shaped on first use through the paragraph
// cache below, so offscreen paragraphs cost nothing until they are measured or
// painted (paint additionally skips fully-clipped text before shaping; see the
// renderer), and the font DB itself is reused across runs via this cache.
//
// Why the engine does NOT share one `FontSystem` across threads (considered and
// rejected): every shaping call needs `&mut FontSystem`, `TextSystem` is reached through
// a `RefCell`, and sharing would need a lock held for the whole shape, serialising anyway. The cold-start levers instead:
// `TextSystem::prewarm` (batch known content serially), template rewraps (clone a shaped
// buffer, re-wrap at another width — no rustybuzz), and `prewarm_parallel` (contents layout
// is about to measure, shaped on the shared worker pool, each thread with its OWN
// `FontSystem` built from a clone of this system's `fontdb::Database`; same DB + same
// cosmic-text ⇒ bit-identical glyphs, inserted through the ordinary cache keys afterwards).
//
// Env overrides (tests/debugging):
// - `RENDRIX_CACHE_DIR`: directory holding `fontdb-v1.cache`.
// - `RENDRIX_NO_FONT_CACHE`: skip both load and save.

const FONT_CACHE_MAGIC: u32 = 0x52445846; // "RDXF"
const FONT_CACHE_VERSION: u32 = 1;

/// Cache key: OS + arch + the font-backend versions that fix the serialized schema.
/// Bump `FONT_CACHE_VERSION` (or extend this) when upgrading cosmic-text/fontdb/ttf-parser.
fn font_cache_key() -> String {
    format!(
        "rendrix-fontdb-v1|{}|{}|cosmic-0.14.2|fontdb-0.16.2|ttf-lang-0.20",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn font_cache_location() -> Option<std::path::PathBuf> {
    std::env::var_os("RENDRIX_NO_FONT_CACHE").is_none().then(font_cache_path)
}

fn font_cache_path() -> std::path::PathBuf {
    use std::path::PathBuf;
    if let Some(dir) = std::env::var_os("RENDRIX_CACHE_DIR") {
        return PathBuf::from(dir).join("fontdb-v1.cache");
    }
    let base: Option<PathBuf> = {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Caches"))
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        }
    };
    base.unwrap_or_else(std::env::temp_dir).join("rendrix").join("fontdb-v1.cache")
}

fn cache_write_u16(out: &mut Vec<u8>, x: u16) {
    out.extend_from_slice(&x.to_le_bytes());
}

fn cache_write_u32(out: &mut Vec<u8>, x: u32) {
    out.extend_from_slice(&x.to_le_bytes());
}

fn cache_write_u64(out: &mut Vec<u8>, x: u64) {
    out.extend_from_slice(&x.to_le_bytes());
}

fn cache_write_str(out: &mut Vec<u8>, s: &str) {
    cache_write_u32(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

struct CacheReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> CacheReader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let s = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(s)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(*self.bytes(1)?.first()?)
    }

    fn u16(&mut self) -> Option<u16> {
        let b: [u8; 2] = self.bytes(2)?.try_into().ok()?;
        Some(u16::from_le_bytes(b))
    }

    fn u32(&mut self) -> Option<u32> {
        let b: [u8; 4] = self.bytes(4)?.try_into().ok()?;
        Some(u32::from_le_bytes(b))
    }

    fn u64(&mut self) -> Option<u64> {
        let b: [u8; 8] = self.bytes(8)?.try_into().ok()?;
        Some(u64::from_le_bytes(b))
    }

    fn str(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        if n > 1 << 20 {
            return None;
        }
        Some(std::str::from_utf8(self.bytes(n)?).ok()?.to_string())
    }
}

/// Map a serialized `fontdb::Language` discriminant back to the enum.
/// fontdb 0.16.2 (ttf-parser 0.20) has 205 variants with discriminants 0..=204;
/// the cache key pins the backend versions, so any other value means corruption.
/// NOTE: this is the *fontdb* `Language`, not `cosmic_text::ttf_parser::Language`
/// (different ttf-parser versions in the tree): `FaceInfo.families` needs the former.
fn language_from_disc(d: u32) -> Option<fontdb::Language> {
    if d <= 204 {
        // Sound: fieldless enum with 1-byte layout, `d` is a valid discriminant
        // in this fontdb/ttf-parser (a wrong bound fails to compile via E0512).
        Some(unsafe { std::mem::transmute::<u8, fontdb::Language>(d as u8) })
    } else {
        None
    }
}

fn width_from_number(n: u16) -> Option<fontdb::Stretch> {
    use fontdb::Stretch as W;
    match n {
        1 => Some(W::UltraCondensed),
        2 => Some(W::ExtraCondensed),
        3 => Some(W::Condensed),
        4 => Some(W::SemiCondensed),
        5 => Some(W::Normal),
        6 => Some(W::SemiExpanded),
        7 => Some(W::Expanded),
        8 => Some(W::ExtraExpanded),
        9 => Some(W::UltraExpanded),
        _ => None,
    }
}

/// Serialize the system-font metadata of `db` to the cache path (atomic write).
/// File-backed faces only; in-memory faces are re-registered via `load_font`.
fn save_font_db_cache(locale: &str, db: &fontdb::Database, path: &std::path::Path) {
    let mut out = Vec::with_capacity(64 * 1024);
    cache_write_u32(&mut out, FONT_CACHE_MAGIC);
    cache_write_u32(&mut out, FONT_CACHE_VERSION);
    cache_write_str(&mut out, &font_cache_key());
    cache_write_str(&mut out, locale);
    // Collect first so an empty DB never clobbers a good cache.
    let mut faces: Vec<(String, &fontdb::FaceInfo)> = Vec::new();
    for face in db.faces() {
        if let fontdb::Source::File(path) = &face.source {
            if let Some(s) = path.to_str() {
                faces.push((s.to_string(), face));
            }
        }
    }
    if faces.is_empty() {
        return;
    }
    cache_write_u32(&mut out, faces.len() as u32);
    for (path_str, face) in &faces {
        let meta = match std::fs::metadata(path_str) {
            Ok(m) => m,
            Err(_) => return,
        };
        let mtime = match meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
            Some(t) => t,
            None => return,
        };
        cache_write_str(&mut out, path_str);
        cache_write_u32(&mut out, face.index);
        cache_write_u64(&mut out, meta.len());
        cache_write_u64(&mut out, mtime.as_secs());
        cache_write_u32(&mut out, mtime.subsec_nanos());
        cache_write_u32(&mut out, face.families.len() as u32);
        for (name, lang) in &face.families {
            cache_write_str(&mut out, name);
            cache_write_u32(&mut out, *lang as u32);
        }
        cache_write_str(&mut out, &face.post_script_name);
        cache_write_u32(&mut out, face.style as u32);
        cache_write_u32(&mut out, face.weight.0 as u32);
        cache_write_u16(&mut out, face.stretch.to_number());
        out.push(face.monospaced as u8);
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Concurrent loaders may publish the same cache. Never write through
    // another loader's temp name after it has been renamed into place.
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!("{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    if let Ok(mut file) = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
        let written = file.write_all(&out);
        drop(file);
        if written.is_err() || std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

/// Rebuild a `fontdb::Database` from the cache path. `None` on any miss,
/// corruption, font change (size/mtime) or key mismatch: the caller falls back
/// to a full system scan.
fn load_font_db_cache(locale: &str, path: &std::path::Path) -> Option<fontdb::Database> {
    // Mobile builds mix embedded faces with system ones, which the path-based cache cannot express.
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let mut r = CacheReader { data: &data, pos: 0 };
    if r.u32()? != FONT_CACHE_MAGIC || r.u32()? != FONT_CACHE_VERSION {
        return None;
    }
    if r.str()? != font_cache_key() || r.str()? != locale {
        return None;
    }
    let n = r.u32()?;
    if n == 0 || n > 100_000 {
        return None;
    }
    let mut db = fontdb::Database::new();
    // Same generic-family defaults cosmic-text installs in `FontSystem::new_with_fonts`.
    db.set_monospace_family("Noto Sans Mono");
    db.set_sans_serif_family("Open Sans");
    db.set_serif_family("DejaVu Serif");
    for _ in 0..n {
        let path_str = r.str()?;
        let index = r.u32()?;
        let size = r.u64()?;
        let sec = r.u64()?;
        let nanos = r.u32()?;
        let meta = std::fs::metadata(&path_str).ok()?;
        if meta.len() != size {
            return None;
        }
        let mtime = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        if mtime.as_secs() != sec || mtime.subsec_nanos() != nanos {
            return None;
        }
        let nfam = r.u32()?;
        if nfam == 0 || nfam > 64 {
            return None;
        }
        let mut families = Vec::with_capacity(nfam as usize);
        for _ in 0..nfam {
            let name = r.str()?;
            let lang = language_from_disc(r.u32()?)?;
            families.push((name, lang));
        }
        let post_script_name = r.str()?;
        let style = match r.u32()? {
            0 => fontdb::Style::Normal,
            1 => fontdb::Style::Italic,
            2 => fontdb::Style::Oblique,
            _ => return None,
        };
        let weight = fontdb::Weight(r.u32()? as u16);
        let stretch = width_from_number(r.u16()?)?;
        let monospaced = match r.u8()? {
            0 => false,
            1 => true,
            _ => return None,
        };
        // `push_face_info` stores the pre-parsed metadata without touching the
        // font file: this is the whole cold-start saving.
        db.push_face_info(fontdb::FaceInfo {
            id: fontdb::ID::dummy(),
            source: fontdb::Source::File(path_str.into()),
            index,
            families,
            post_script_name,
            style,
            weight,
            stretch,
            monospaced,
        });
    }
    if r.pos != data.len() {
        return None;
    }
    Some(db)
}

impl TextMeasurer for TextSystem {
    fn measure(&mut self, content: &InlineContent, max_width: Option<f32>) -> (f32, f32) {
        if content.runs.iter().all(|r| r.text.is_empty() && !r.is_break) {
            return (0.0, 0.0);
        }
        // Min-content: the longest unbreakable word, not a glyph. Layout breaks an over-long word
        // (so it does not overflow its box), but that must not shrink intrinsic sizes: auto grid
        // and table columns and fit-content boxes start from min-content.
        let wraps = !matches!(content.container.white_space, WhiteSpace::NoWrap | WhiteSpace::Pre);
        if max_width == Some(0.0) && wraps && content.container.word_break != WordBreak::BreakAll && content.container.overflow_wrap != rendrix_css::OverflowWrap::Anywhere && !content.container.writing_mode.is_vertical() {
            let natural = self.paragraph(content, None);
            let longest = longest_word(&natural);
            let p = self.paragraph(content, Some(longest.ceil()));
            return (p.width.ceil(), p.height.ceil());
        }
        let p = self.paragraph(content, max_width);
        // Vertical writing modes lay the inline axis down the page: `max_width` limits the
        // column's inline extent (its physical height) and the paragraph's stacked lines run
        // across the block axis (physical width). Measurement therefore reports physical
        // width = block extent, height = inline extent.
        if content.container.writing_mode.is_vertical() {
            return (p.height.ceil(), p.width.ceil());
        }
        // A wrapped paragraph is as wide as its widest line; ceil avoids sub-pixel re-wrapping at the final size.
        (p.width.ceil(), p.height.ceil())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rendrix_css::ComputedStyle;
    use rendrix_layout::InlineRun;
    use std::sync::Arc;

    fn content(text: &str, size: f32) -> InlineContent {
        let mut s = ComputedStyle::default();
        s.font_size = size;
        let s = Arc::new(s);
        InlineContent::new(vec![InlineRun { text: text.into(), style: s.clone(), node: 1, is_break: false }], s)
    }

    /// A stable signature of everything measurement/paint consumes from a paragraph. Hashing f32
    /// bits (not `==`) makes even a sub-ULP change in glyph position fail the assertion, so an
    /// optimization cannot silently change rendered geometry while "still looking about right".
    fn snapshot(p: &Paragraph) -> String {
        let mut s = format!("{}|{}|{}|{}|", p.width.to_bits(), p.height.to_bits(), p.line_count, p.text);
        for g in &p.glyphs {
            s.push_str(&format!("g:{}/{}/{}/{}/{};", g.glyph.x.to_bits(), g.glyph.w.to_bits(), g.glyph.start, g.glyph.end, g.glyph.metadata));
        }
        for seg in &p.segments {
            s.push_str(&format!("s:{}/{}/{}/{}/{};", seg.run, seg.x.to_bits(), seg.w.to_bits(), seg.line_y.to_bits(), seg.line_height.to_bits()));
        }
        s
    }

    #[test]
    fn lines_flow_around_a_float() {
        use rendrix_layout::{FloatBand, FloatWrap};
        let mut t = TextSystem::new();
        let mut s = ComputedStyle::default();
        s.font_size = 16.0;
        s.line_height = rendrix_css::LineHeight::Px(20.0);
        let s = Arc::new(s);
        let text = "The quick brown fox jumps over the lazy dog and then keeps running well past the float on the left";
        let content = InlineContent::new(vec![InlineRun { text: text.into(), style: s.clone(), node: 1, is_break: false }], s.clone());
        let plain = t.paragraph(&content, Some(240.0));
        let wrap = FloatWrap { bands: vec![FloatBand { top: 0.0, bottom: 60.0, left: 120.0, right: 0.0 }] };
        let wrapped = t.paragraph(&content.clone().with_float_wrap(Arc::new(wrap)), Some(240.0));
        assert!(wrapped.height > plain.height, "narrower first lines need more room: {} vs {}", wrapped.height, plain.height);
        let first = wrapped.glyphs.first().expect("glyphs").glyph.x;
        assert!(first >= 119.0, "text starts to the right of the float: {first}");
        let mut seen_below = false;
        for seg in &wrapped.segments {
            if seg.line_top + seg.line_height <= 60.0 {
                assert!(seg.x >= 119.0, "a line beside the float stays clear of it: {seg:?}");
            } else {
                seen_below = true;
                assert!(seg.x < 1.0, "a line below the float uses the full width: {seg:?}");
            }
        }
        assert!(seen_below, "some text falls below the float");
        // Caret and hit testing stay consistent with the painted lines.
        let (x, _, _) = t.caret_in(&wrapped, 0, 20.0);
        assert!(x >= 119.0);
        let byte = t.hit_in(&wrapped, 5.0, 5.0);
        assert_eq!(byte, 0, "a click inside the float maps to the first line, not past it");
    }

    #[test]
    fn measures_and_wraps() {
        let mut t = TextSystem::new();
        let c = content("hello world this wraps over several lines", 16.0);
        let (w_full, h_one) = t.measure(&c, None);
        assert!(w_full > 100.0 && h_one > 10.0 && h_one < 40.0, "single line: {w_full}x{h_one}");
        let (w, h) = t.measure(&c, Some(w_full / 3.0));
        assert!(w <= w_full / 3.0 + 1.0, "wrapped width {w} within limit");
        assert!(h >= h_one * 2.5, "wrapped to several lines: {h} vs {h_one}");
        let (_, h_big) = t.measure(&content("hello world this wraps over several lines", 32.0), None);
        assert!(h_big > h_one * 1.6, "bigger font is taller");
    }

    fn styled(text: &str, wrap: TextWrapStyle, align: TextAlign) -> InlineContent {
        let mut s = ComputedStyle::default();
        s.font_size = 16.0;
        s.text_wrap_style = wrap;
        s.text_align = align;
        let s = Arc::new(s);
        InlineContent::new(vec![InlineRun { text: text.into(), style: s.clone(), node: 1, is_break: false }], s)
    }

    fn line_widths(p: &Paragraph) -> Vec<f32> {
        let mut out: Vec<(f32, f32, f32)> = Vec::new();
        for g in &p.glyphs {
            match out.last_mut() {
                Some((y, _, r)) if *y == g.line_y => *r = r.max(g.glyph.x + g.glyph.w),
                _ => out.push((g.line_y, g.glyph.x, g.glyph.x + g.glyph.w)),
            }
        }
        out.into_iter().map(|(_, l, r)| r - l).collect()
    }

    #[test]
    fn min_content_is_the_longest_word() {
        let mut t = TextSystem::new();
        let (word, _) = t.measure(&content("Studio", 16.0), None);
        let (min, h) = t.measure(&content("Studio", 16.0), Some(0.0));
        let (_, line) = t.measure(&content("x", 16.0), None);
        assert!((min - word).abs() <= 1.0 && h <= line + 1.0, "a single word is not broken into letters: {min}x{h} vs {word}");
        let (long, _) = t.measure(&content("internationalization", 16.0), None);
        let (min2, h2) = t.measure(&content("a internationalization b", 16.0), Some(0.0));
        assert!((min2 - long).abs() <= 1.0, "the longest word sets min-content: {min2} vs {long}");
        assert!(h2 > line * 2.5, "and every word gets its own line: {h2}");
        let (dash, _) = t.measure(&content("well-known", 16.0), Some(0.0));
        assert!(dash < word + 10.0 && dash < t.measure(&content("well-known", 16.0), None).0, "a break is allowed after a hyphen");
    }

    #[test]
    fn text_wrap_balance_evens_out_lines() {
        let mut t = TextSystem::new();
        let text = "Ship faster with a runtime that draws real CSS on the GPU";
        let (full, _) = t.measure(&styled(text, TextWrapStyle::Auto, TextAlign::Left), None);
        let w = full * 0.85; // two lines: one long, one short
        let auto = t.paragraph(&styled(text, TextWrapStyle::Auto, TextAlign::Left), Some(w));
        let bal = t.paragraph(&styled(text, TextWrapStyle::Balance, TextAlign::Left), Some(w));
        assert_eq!(auto.line_count, 2);
        assert_eq!(bal.line_count, 2, "balance keeps the line count");
        let (a, b) = (line_widths(&auto), line_widths(&bal));
        let spread = |v: &[f32]| v.iter().cloned().fold(0.0f32, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min);
        assert!(spread(&b) < spread(&a) * 0.5, "balanced lines are close in length: {b:?} vs {a:?}");
        assert!(b.iter().all(|x| *x <= w + 0.5), "and still fit");
        let (mw, _) = t.measure(&styled(text, TextWrapStyle::Balance, TextAlign::Left), Some(w));
        assert!(mw < w * 0.8, "measurement agrees with the balanced lines: {mw} vs {w}");

        let centred = t.paragraph(&styled(text, TextWrapStyle::Balance, TextAlign::Center), Some(w));
        let left = centred.glyphs.first().unwrap().glyph.x;
        assert!(left > 0.0, "centred balanced lines sit in the middle of the full width: {left}");
    }

    #[test]
    fn text_wrap_pretty_avoids_a_lonely_last_word() {
        let mut t = TextSystem::new();
        // Find a width that leaves one word alone on the last line, then ask for pretty.
        let text = "The quick brown fox jumps over the lazy dog again";
        let probe = styled(text, TextWrapStyle::Auto, TextAlign::Left);
        let (full, _) = t.measure(&probe, None);
        let mut w = full - 1.0;
        while last_line_words(&t.paragraph(&probe, Some(w))) != 1 && w > full * 0.4 {
            w -= 1.0;
        }
        assert_eq!(last_line_words(&t.paragraph(&probe, Some(w))), 1, "test setup: an orphan at {w}");
        let pretty = t.paragraph(&styled(text, TextWrapStyle::Pretty, TextAlign::Left), Some(w));
        assert!(last_line_words(&pretty) >= 2, "pretty moves a word down");
        assert_eq!(pretty.line_count, t.paragraph(&probe, Some(w)).line_count);
    }

    #[test]
    fn vertical_writing_mode_measures_in_physical_axes() {
        let mut t = TextSystem::new();
        // Short words and a limit derived from this machine's own measurement: no assertion here
        // may depend on a metric the platform's fallback font chooses.
        let text = "aa bb cc dd ee ff gg hh";
        let mut style = ComputedStyle::default();
        style.font_size = 16.0;
        style.writing_mode = rendrix_css::WritingMode::VerticalRl;
        let style = Arc::new(style);
        let runs = vec![InlineRun { text: text.into(), style: style.clone(), node: 1, is_break: false }];
        let (_, full_inline) = t.measure(&InlineContent::new(runs.clone(), style.clone()), None);
        let limit = full_inline / 3.0;

        let (w, h) = t.measure(&InlineContent::new(runs.clone(), style.clone()), Some(limit));
        // The same content measured the ordinary way is the same paragraph, so the vertical
        // result must be exactly that one with the axes swapped — not approximately.
        let mut flat = ComputedStyle::default();
        flat.font_size = 16.0;
        let flat = Arc::new(flat);
        let flat_runs = vec![InlineRun { text: text.into(), style: flat.clone(), node: 1, is_break: false }];
        let (flat_w, flat_h) = t.measure(&InlineContent::new(flat_runs, flat), Some(limit));
        assert_eq!((w, h), (flat_h, flat_w), "vertical text is horizontal text with the axes swapped");

        // And the size parameter really does bound the inline (vertical) extent: standing in
        // columns is shorter than one line and no narrower than it.
        // Measurement rounds up to whole pixels, so a line that fits can report one pixel over.
        assert!(h <= limit.ceil(), "the inline extent obeys the limit: {h} <= {limit:.2}");
        assert!(h < full_inline, "columns are shorter than one line: {h} < {full_inline}");
    }

    #[test]
    fn cache_reuses_shaping() {
        let mut t = TextSystem::new();
        let c = content("cached", 16.0);
        t.measure(&c, Some(200.0));
        let n = t.shape_count + t.rewrap_count;
        t.measure(&c, Some(200.0));
        t.paragraph(&c, Some(200.0));
        assert_eq!(t.shape_count + t.rewrap_count, n);
        t.measure(&c, Some(300.0));
        assert_eq!(t.shape_count + t.rewrap_count, n, "a wider width reuses the unconstrained layout already shaped");
        t.measure(&c, Some(500.0));
        assert_eq!(t.shape_count + t.rewrap_count, n);
        t.measure(&c, Some(20.0));
        // A width that forces wrapping gets its own layout; with a template already
        // shaped, that build is a clone+rewrap rather than a second rustybuzz shape.
        assert_eq!(t.shape_count + t.rewrap_count, n + 1, "a width that forces wrapping needs its own layout");
        assert_eq!(t.rewrap_count, 1, "the wrapped variant is built by template rewrap");
    }

    #[test]
    fn nowrap_widths_share_one_shaping() {
        let mut t = TextSystem::new();
        let mut s = ComputedStyle::default();
        s.font_size = 16.0;
        s.white_space = WhiteSpace::NoWrap;
        let s = Arc::new(s);
        let c = InlineContent::new(
            vec![InlineRun { text: "nowrap text that would wrap if allowed".into(), style: s.clone(), node: 1, is_break: false }],
            s,
        );
        let shapes = t.shape_count;
        let reference = snapshot(&t.paragraph(&c, None));
        // Layout asks for min-content (0), max-content (None) and a definite width;
        // none of them can change a nowrap paragraph's geometry.
        for w in [Some(0.0), Some(120.0), Some(600.0)] {
            let p = t.paragraph(&c, w);
            assert_eq!(snapshot(&p), reference, "nowrap geometry must not depend on width {w:?}");
            assert_eq!(p.wrap, None, "nowrap paragraphs carry no wrapping constraint");
        }
        assert_eq!(t.shape_count, shapes + 1, "all widths share a single shaping");
    }

    #[test]
    fn quantized_widths_share_shaping() {
        let mut t = TextSystem::new();
        let c = content("hello world this wraps over several lines when the width is narrow", 16.0);
        let (nw, _) = t.measure(&c, None);
        assert!(nw > 160.0, "test needs wrapping content, natural width {nw}");
        // `build`s = full shapes + template rewraps (a rewrap serves a new bucket once
        // the content has a shaped template; either way, one build per bucket).
        let n0 = t.shape_count + t.rewrap_count;
        let (w1, h1) = t.measure(&c, Some(150.1));
        assert_eq!(t.shape_count + t.rewrap_count, n0 + 1, "the unconstrained shape is already cached; one bucket build");
        let (w2, h2) = t.measure(&c, Some(150.4));
        assert_eq!(t.shape_count + t.rewrap_count, n0 + 1, "same 0.5px bucket shares the shaping");
        assert_eq!((w1, h1), (w2, h2));
        assert!(t.cache_hits >= 2, "bucket lookups hit: {}", t.cache_hits);
        // Wrap-correctness: the bucket paragraph was shaped at the bucket floor, so it fits.
        for w in [150.1f32, 150.4] {
            let p = t.paragraph(&c, Some(w));
            assert_eq!(p.wrap, Some(150.0));
            assert!(p.width <= w, "shaped width {} fits requested {w}", p.width);
            assert!(p.height > h1 * 0.99, "still wrapped");
        }
        t.measure(&c, Some(160.1));
        assert_eq!(t.shape_count + t.rewrap_count, n0 + 2, "a new bucket builds once more");
        assert!(t.hit_rate() > 0.4, "hit rate {}", t.hit_rate());
    }

    #[test]
    fn cache_evicts_lru_instead_of_clearing() {
        let mut t = TextSystem::new();
        let n = PARA_CACHE_CAP + 52;
        let mut last = content("placeholder", 16.0);
        for i in 0..n {
            last = content(&format!("eviction probe paragraph number {i}"), 16.0);
            t.measure(&last, Some(200.0));
        }
        assert_eq!(t.cache_len(), PARA_CACHE_CAP, "cache stays capped without a full clear");
        let shapes = t.shape_count;
        // The most recent content is still hot: no reshaping.
        t.measure(&last, Some(200.0));
        assert_eq!(t.shape_count, shapes, "recent entries survive; hits={}", t.cache_hits);
        // The earliest content was evicted long ago: reshapes instead of hitting a cleared cache.
        let first = content("eviction probe paragraph number 0", 16.0);
        t.measure(&first, Some(200.0));
        assert!(t.shape_count > shapes, "evicted entries reshape on demand");
        assert_eq!(t.cache_len(), PARA_CACHE_CAP);
    }

    #[test]
    fn empty_text_has_no_size() {
        let mut t = TextSystem::new();
        assert_eq!(t.measure(&content("", 16.0), None), (0.0, 0.0));
    }

    #[test]
    fn caret_and_hit_testing_are_consistent() {
        let mut t = TextSystem::new();
        let c = content("abcdef", 20.0);
        let (x0, _, h) = t.caret(&c, None, 0);
        let (x3, _, _) = t.caret(&c, None, 3);
        let (x6, _, _) = t.caret(&c, None, 6);
        assert!(x0 < 1.0 && x3 > x0 && x6 > x3 && h > 10.0, "{x0} {x3} {x6} {h}");
        assert_eq!(t.hit(&c, None, x3 + 1.0, 5.0), 3);
        assert_eq!(t.hit(&c, None, x6 + 50.0, 5.0), 6);
        let rects = t.selection_rects(&c, None, 1, 4);
        assert_eq!(rects.len(), 1);
        assert!(rects[0][0] > 0.0 && rects[0][2] > 0.0);
    }

    #[test]
    fn variable_fonts_follow_weight_and_variation_settings() {
        let mut t = TextSystem::new();
        let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/inter-variable-wght.woff2")).unwrap();
        t.load_font_face(data, "VarInter", None, false);
        let styled = |weight: u16, vars: &[([u8; 4], f32)]| {
            let mut s = ComputedStyle::default();
            s.font_size = 32.0;
            s.font_family = vec!["VarInter".to_string()].into();
            s.font_weight = weight;
            s.font_variations = vars.to_vec();
            let s = Arc::new(s);
            InlineContent::new(vec![InlineRun { text: "Hamburgefonstiv".into(), style: s.clone(), node: 1, is_break: false }], s)
        };
        let w = |t: &mut TextSystem, c: &InlineContent| t.measure(c, None).0;
        let (thin, regular, black) = (w(&mut t, &styled(100, &[])), w(&mut t, &styled(400, &[])), w(&mut t, &styled(900, &[])));
        assert!(thin < regular && regular < black, "the wght axis follows font-weight: {thin} {regular} {black}");
        // `font-variation-settings` wins over the weight.
        let set = w(&mut t, &styled(400, &[(*b"wght", 900.0)]));
        assert!((set - black).abs() < 0.5, "{set} vs {black}");
        // And the glyphs are drawn at that weight: more ink.
        let ink = |t: &mut TextSystem, c: &InlineContent| {
            let p = t.paragraph(c, None);
            let g = &p.glyphs[0];
            let phys = g.glyph.physical((0.0, g.line_y), 1.0);
            let r = t.raster(phys.cache_key).expect("glyph");
            r.rgba.chunks(4).map(|px| px[3] as u32).sum::<u32>()
        };
        let (light_ink, heavy_ink) = (ink(&mut t, &styled(100, &[])), ink(&mut t, &styled(900, &[])));
        assert!(heavy_ink > light_ink * 2, "{light_ink} {heavy_ink}");
    }

    #[test]
    fn rasterizes_visible_glyphs() {
        let mut t = TextSystem::new();
        let p = t.paragraph(&content("Hi", 24.0), None);
        let g = &p.glyphs[0];
        let phys = g.glyph.physical((0.0, g.line_y), 1.0);
        let r = t.raster(phys.cache_key).expect("'H' has pixels");
        assert!(r.width > 4 && r.height > 8);
        assert!(r.rgba.chunks(4).any(|px| px[3] > 200), "has opaque coverage");
    }

    #[test]
    fn hard_breaks_make_lines() {
        let mut t = TextSystem::new();
        let s = Arc::new(ComputedStyle::default());
        let c = InlineContent::new(
            vec![
                InlineRun { text: "a".into(), style: s.clone(), node: 1, is_break: false },
                InlineRun { text: String::new(), style: s.clone(), node: 1, is_break: true },
                InlineRun { text: "b".into(), style: s.clone(), node: 1, is_break: false },
            ],
            s,
        );
        let (_, h) = t.measure(&c, None);
        assert!(h >= 2.0 * 16.0 * 1.1, "two lines: {h}");
    }

    #[test]
    fn paragraph_records_line_count() {
        let mut t = TextSystem::new();
        let one = t.paragraph(&content("a single line", 16.0), None);
        assert_eq!(one.line_count, 1, "one visual line");
        let two = t.paragraph(&content("first line\nsecond line", 16.0), None);
        assert_eq!(two.line_count, 2, "two newline-separated visual lines");
    }

    // ---- Cache-correctness / measurement-identity guards ---------------------------------------
    // These pin the *result* of shaping (glyph geometry, not just counts), so any future
    // prewarm/batching/parallelization cannot change what is rendered without failing here.

    /// Contents exercising the paths that rewrapping must survive: wrapping, single words,
    /// spaces, CJK (glyph wrap fallback), hard breaks, uppercase transform.
    fn identity_corpus() -> Vec<InlineContent> {
        let mut out = vec![
            content("Item number 5 with some descriptive text", 14.0),
            content("hello world with several words to wrap around a narrow column", 16.0),
            content("supercalifragilisticexpialidocious", 12.0),
            content("  leading and trailing spaces  ", 16.0),
            content("mixed script 日本語 and latin text", 15.0),
            content("", 16.0),
        ];
        // Hard break between two runs.
        let s = Arc::new(ComputedStyle::default());
        out.push(InlineContent::new(
            vec![
                InlineRun { text: "first line".into(), style: s.clone(), node: 1, is_break: false },
                InlineRun { text: String::new(), style: s.clone(), node: 1, is_break: true },
                InlineRun { text: "second line".into(), style: s.clone(), node: 1, is_break: false },
            ],
            s.clone(),
        ));
        // Two runs with different font sizes (separate cosmic spans).
        let big = ComputedStyle { font_size: 24.0, ..Default::default() };
        out.push(InlineContent::new(
            vec![
                InlineRun { text: "small ".into(), style: s.clone(), node: 1, is_break: false },
                InlineRun { text: "BIG".into(), style: Arc::new(big), node: 1, is_break: false },
            ],
            s.clone(),
        ));
        out
    }

    /// A width for each corpus entry that forces wrapping (so rewrap and full shape
    /// actually produce multi-line layouts).
    fn narrow_widths() -> Vec<Option<f32>> {
        vec![
            Some(60.0), Some(80.0), Some(30.0), Some(40.0), Some(60.0), Some(10.0),
            Some(30.0), Some(40.0),
        ]
    }

    #[test]
    fn rewrap_is_measurement_identical() {
        // System `fresh` full-shapes every width from scratch; system `rewrapped`
        // builds one width first (creating the template) and then serves the same
        // width by clone+rewrap. The snapshots must agree bit for bit.
        for (i, c) in identity_corpus().iter().enumerate() {
            for w in [narrow_widths()[i], Some(0.0), None] {
                let mut fresh = TextSystem::new();
                let direct = snapshot(&fresh.paragraph(c, w));
                let mut rewrapped = TextSystem::new();
                // First build a different width: this creates the template.
                let _ = rewrapped.paragraph(c, if w == Some(0.0) { Some(137.0) } else { Some(0.0) });
                let via_template = snapshot(&rewrapped.paragraph(c, w));
                assert_eq!(via_template, direct, "corpus[{i}] at width {w:?}: rewrap == fresh full shape");
            }
        }
    }

    #[test]
    fn prewarm_parallel_matches_on_demand_and_leaves_hits() {
        let mut corpus = identity_corpus();
        // The parallel path engages only above its threshold; pad with unique fillers.
        for i in 0..PREWARM_PARALLEL_MIN {
            corpus.push(content(&format!("filler paragraph {i} with a few wrapped words"), 14.0));
        }
        // On-demand baseline: every paragraph shaped through the normal path.
        let mut on_demand = TextSystem::new();
        let expected: Vec<String> = corpus.iter().map(|c| snapshot(&on_demand.paragraph(c, None))).collect();

        // Prewarmed system: workers shape, the cache serves afterwards.
        let mut prewarmed = TextSystem::new();
        let arcs: Vec<Arc<InlineContent>> = corpus.iter().map(|c| Arc::new(c.clone())).collect();
        prewarmed.prewarm_parallel(&arcs, 4);
        for (c, want) in corpus.iter().zip(&expected) {
            assert_eq!(&snapshot(&prewarmed.paragraph(c, None)), want, "prewarmed paragraph == on-demand paragraph");
        }
        // Post-prewarm lookups must be pure cache hits.
        let (shapes, rewraps, hits) = (prewarmed.shape_count, prewarmed.rewrap_count, prewarmed.cache_hits);
        for c in &corpus {
            let _ = prewarmed.paragraph(c, None);
        }
        assert_eq!(prewarmed.shape_count, shapes, "post-prewarm lookup does not full-shape");
        assert_eq!(prewarmed.rewrap_count, rewraps, "post-prewarm lookup does not rewrap");
        assert!(prewarmed.cache_hits > hits, "post-prewarm lookup is a cache hit");
    }

    #[test]
    fn memoized_shape_is_measurement_identical() {
        let mut t = TextSystem::new();
        let c = content("the quick brown fox jumps over the lazy dog", 17.0);
        let first = snapshot(&t.paragraph(&c, Some(180.0)));
        let shapes = t.shape_count;
        // Several repeat lookups (including via `measure`) must all serve the cached paragraph.
        for _ in 0..5 {
            assert_eq!(snapshot(&t.paragraph(&c, Some(180.0))), first);
            assert!(t.measure(&c, Some(180.0)).0 > 0.0);
        }
        assert_eq!(t.shape_count, shapes, "repeats never re-shape");
        assert_eq!(snapshot(&t.paragraph(&c, Some(180.0))), first, "cache hit == fresh shape");
    }

    #[test]
    fn width_bucket_hit_matches_fresh_shape() {
        let mut t = TextSystem::new();
        let c = content("a wrapped sentence that needs more than one line at this width", 16.0);
        // 150.1 and 150.4 land in the same 0.5px bucket (floor 150.0).
        assert_eq!(quantize_width(150.1), quantize_width(150.4));
        assert_eq!(width_bits(quantize_width(150.1)), width_bits(quantize_width(150.4)));
        let at_floor = {
            let mut fresh = TextSystem::new();
            let p = fresh.paragraph(&c, Some(150.0));
            snapshot(&p)
        };
        let at_150_1 = snapshot(&t.paragraph(&c, Some(150.1)));
        let at_150_4 = snapshot(&t.paragraph(&c, Some(150.4)));
        assert_eq!(at_150_1, at_150_4, "both widths in a bucket share one paragraph object");
        assert_eq!(at_150_1, at_floor, "bucket shape == a directly-shaped bucket floor");
        // Guard the quantiser's defensive edges (non-finite / negative → zero bucket).
        assert_eq!(quantize_width(f32::NAN), 0.0);
        assert_eq!(quantize_width(f32::INFINITY), 0.0);
        assert_eq!(quantize_width(-12.0), 0.0);
    }

    #[test]
    fn eviction_then_reshape_is_measurement_identical() {
        let mut t = TextSystem::new();
        let c = content("identity survives an LRU eviction: measure me twice", 16.0);
        let before = snapshot(&t.paragraph(&c, Some(220.0)));
        // Force the original entry out of the paragraph cache. The content's template
        // survives, so the rebuild is a clone+rewrap (still one new paragraph).
        for i in 0..(PARA_CACHE_CAP + 8) {
            let other = content(&format!("filler paragraph {i} with enough words to shape"), 16.0);
            t.measure(&other, Some(220.0));
        }
        assert!(t.cache_len() <= PARA_CACHE_CAP);
        let (shapes, rewraps) = (t.shape_count, t.rewrap_count);
        let after = snapshot(&t.paragraph(&c, Some(220.0)));
        assert_eq!(after, before, "a re-built paragraph is bit-for-bit the original");
        assert!(
            t.shape_count + t.rewrap_count > shapes + rewraps,
            "evicted entries rebuild on demand (full shape or template rewrap)"
        );
    }

    #[test]
    fn prewarm_is_opt_in_dedup_and_identity_preserving() {
        let c = content("prewarm this paragraph and then measure it", 16.0);
        // Baseline: shape on demand in a fresh system.
        let mut baseline = TextSystem::new();
        let expected = snapshot(&baseline.paragraph(&c, Some(240.0)));
        let expected_shapes = baseline.shape_count;

        // Prewarm a second system, then look the paragraph up again.
        let mut warmed = TextSystem::new();
        warmed.prewarm(std::iter::once((&c, Some(240.0))));
        assert_eq!(warmed.shape_count, expected_shapes, "prewarm shapes each item exactly once");
        let shapes_after_prewarm = warmed.shape_count;
        assert_eq!(snapshot(&warmed.paragraph(&c, Some(240.0))), expected, "prewarm result identical");
        assert_eq!(warmed.shape_count, shapes_after_prewarm, "post-prewarm lookup is a cache hit");
        assert_eq!(snapshot(&warmed.paragraph(&c, Some(240.0))), expected);
    }

    #[test]
    fn instrumentation_counters_are_monotonic() {
        let mut t = TextSystem::new();
        let (shapes, nanos, hits) = (t.shape_count, t.shape_nanos, t.cache_hits);
        let c = content("instrumentation counters must advance with real work", 16.0);
        t.measure(&c, Some(200.0));
        assert!(t.shape_count > shapes, "shape_count advances");
        assert!(t.shape_nanos >= nanos, "shape_nanos never decreases");
        assert!(t.cache_hits >= hits);
        // The font-DB phase timer reports the background load after the first font use.
        assert!(super::last_font_db_load_nanos() > 0, "the loader thread has finished by now");
        let _ = super::last_font_db_cache_hit();
    }

    fn with_font_cache_dir(f: impl FnOnce(std::path::PathBuf)) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("rendrix-fontcache-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        f(dir.join("fontdb-v1.cache"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn font_db_cache_roundtrip_preserves_faces() {
        with_font_cache_dir(|path| {
            let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string());
            // Cold: no cache file yet.
            assert!(load_font_db_cache(&locale, &path).is_none(), "miss on empty dir");
            // A full scan populates the cache as a side effect. The DB loads on a
            // background thread now, so join it before asserting on the file.
            let mut sys = TextSystem::with_font_cache(Some(path.clone()));
            let _ = sys.fonts();
            assert!(path.is_file(), "scan writes the cache");
            let db = load_font_db_cache(&locale, &path).expect("roundtrip hit");
            let (mut a, mut b): (Vec<_>, Vec<_>) =
                (sys.fonts().db().faces().collect(), db.faces().collect());
            assert_eq!(a.len(), b.len(), "no faces lost");
            assert!(!a.is_empty(), "system has fonts");
            // Both iterate in insertion order; spot-check the first 32 faces field by field.
            a.truncate(32);
            b.truncate(32);
            for (x, y) in a.iter().zip(b.iter()) {
                assert_eq!(x.index, y.index);
                assert_eq!(x.families, y.families);
                assert_eq!(x.post_script_name, y.post_script_name);
                assert_eq!(x.style, y.style);
                assert_eq!(x.weight, y.weight);
                assert_eq!(x.stretch, y.stretch);
                assert_eq!(x.monospaced, y.monospaced);
                match (&x.source, &y.source) {
                    (fontdb::Source::File(p), fontdb::Source::File(q)) => assert_eq!(p, q),
                    other => panic!("system faces are file-backed: {other:?}"),
                }
            }
            // A cache-built system resolves the same families as a scanned one.
            let mut cached = TextSystem::with_font_cache(Some(path.clone()));
            let _ = cached.fonts();
            assert_eq!(cached.installed, sys.installed, "same installed-family set");
        });
    }

    #[test]
    fn font_db_cache_rejects_garbage_and_tampering() {
        with_font_cache_dir(|path| {
            let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string());
            // Garbage bytes.
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&path, b"definitely not a font cache").unwrap();
            assert!(load_font_db_cache(&locale, &path).is_none(), "garbage rejected");
            // Truncated magic.
            std::fs::write(&path, &FONT_CACHE_MAGIC.to_le_bytes()[..2]).unwrap();
            assert!(load_font_db_cache(&locale, &path).is_none(), "truncation rejected");
            // Valid cache, then tampered: wrong locale, trailing bytes, truncation.
            // The scan (and cache write) happen on the loader thread; join it first.
            let mut _sys = TextSystem::with_font_cache(Some(path.clone()));
            let _ = _sys.fonts();
            assert!(load_font_db_cache(&locale, &path).is_some());
            assert!(load_font_db_cache("xx-OTHER-LOCALE-xx", &path).is_none(), "locale-keyed");
            let mut bytes = std::fs::read(&path).unwrap();
            bytes.push(0xAA);
            std::fs::write(&path, &bytes).unwrap();
            assert!(load_font_db_cache(&locale, &path).is_none(), "trailing bytes rejected");
            bytes.pop();
            bytes.pop();
            std::fs::write(&path, &bytes).unwrap();
            assert!(load_font_db_cache(&locale, &path).is_none(), "truncation rejected");
            // Oversized family count guard.
            assert!(language_from_disc(205).is_none(), "out-of-range language rejected");
            assert!(language_from_disc(u32::MAX).is_none());
            assert!(width_from_number(0).is_none() && width_from_number(10).is_none());
        });
    }
}
