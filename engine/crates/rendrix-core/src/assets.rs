//! Asset access and decoded image storage.

use rendrix_sched::{Cancel, Priority, Tasks};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Where the engine reads relative resources (stylesheets, images, fonts).
pub trait AssetProvider {
    fn read(&self, path: &str) -> Option<Vec<u8>>;
}

fn normalize(path: &str) -> String {
    let p = path.split(['?', '#']).next().unwrap_or(path);
    let p = p.trim_start_matches("./").trim_start_matches('/');
    p.replace('\\', "/")
}

#[derive(Default)]
pub struct MapAssets(pub HashMap<String, Vec<u8>>);

impl AssetProvider for MapAssets {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.get(&normalize(path)).cloned()
    }
}

/// Reads from a directory, refusing paths that escape it.
pub struct DirAssets(pub PathBuf);

impl AssetProvider for DirAssets {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let rel = normalize(path);
        if rel.split('/').any(|c| c == "..") {
            return None;
        }
        std::fs::read(self.0.join(rel)).ok()
    }
}

#[derive(Clone)]
pub struct ImageEntry {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    /// Straight RGBA8, or empty while the picture is still being decoded (see [`Images::get`]).
    pub rgba: Arc<Vec<u8>>,
    /// Mean alpha (0..1) of the decoded bitmap, computed once at decode time.
    /// Used by `mask-image` (average-alpha masking) without re-scanning pixels per frame.
    pub avg_alpha: f32,
}

fn average_alpha(rgba: &[u8]) -> f32 {
    if rgba.is_empty() {
        return 0.0;
    }
    let sum: u64 = rgba.chunks_exact(4).map(|p| p[3] as u64).sum();
    sum as f32 / (rgba.len() / 4) as f32 / 255.0
}

impl ImageEntry {
    pub fn is_decoded(&self) -> bool {
        !self.rgba.is_empty()
    }
}

type Decoded = Option<(u32, u32, Vec<u8>)>;

/// Pictures being decoded on the worker pool, for one engine.
struct Decoder {
    tasks: Tasks,
    /// Encoded bytes by URL, kept in case the pixels are needed before the worker gets to them.
    waiting: HashMap<String, Arc<Vec<u8>>>,
    /// Results not collected yet, so checking for them does not need the channel.
    arrived: Arc<AtomicUsize>,
    tx: Sender<(String, Decoded)>,
    rx: Receiver<(String, Decoded)>,
}

/// What [`Images::collect`] found.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Collected {
    pub decoded: usize,
    /// Pictures whose header was fine but whose data was not: they have no size after all.
    pub broken: usize,
}

/// Pictures smaller than this decode faster than handing them to another thread takes.
const BACKGROUND_MIN_PIXELS: u64 = 64 * 64;

#[derive(Default)]
pub struct Images {
    decoder: Option<Decoder>,
    by_url: HashMap<String, Option<ImageEntry>>,
    next_id: u32,
    pub pending_upload: Vec<ImageEntry>,
    /// Rasterized inline `<svg>` subtrees, keyed by hosting element id. The entry is
    /// keyed on the serialized markup plus the raster size, so DOM or layout changes
    /// re-rasterize while identical frames reuse the uploaded texture.
    svg_inline: HashMap<u32, (String, u32, u32, ImageEntry)>,
}

impl Images {
    /// Decode large pictures on the worker pool from now on instead of when first asked for.
    pub fn decode_in_background(&mut self) {
        if self.decoder.is_none() {
            let (tx, rx) = channel();
            self.decoder = Some(Decoder { tasks: Tasks::default(), waiting: HashMap::new(), arrived: Arc::default(), tx, rx });
        }
    }

    /// Pictures still being decoded.
    pub fn decoding(&self) -> usize {
        self.decoder.as_ref().map_or(0, |d| d.waiting.len())
    }

    /// Whether [`Images::collect`] would find something.
    pub fn has_arrivals(&self) -> bool {
        self.decoder.as_ref().is_some_and(|d| d.arrived.load(Acquire) > 0)
    }

    /// Take over what the workers finished: decoded pictures are queued for upload.
    pub fn collect(&mut self) -> Collected {
        let mut out = Collected::default();
        while let Some((url, result)) = self.decoder.as_ref().and_then(|d| d.rx.try_recv().ok()) {
            if let Some(d) = &mut self.decoder {
                d.arrived.fetch_sub(1, AcqRel);
                // `get_pixels` did not wait for this one.
                if d.waiting.remove(&url).is_none() {
                    continue;
                }
            }
            if self.settle(&url, result).is_some() {
                out.decoded += 1;
            } else {
                out.broken += 1;
            }
        }
        out
    }

    /// Put the pixels of a picture whose size is already known in place.
    fn settle(&mut self, url: &str, result: Decoded) -> Option<ImageEntry> {
        let slot = self.by_url.get_mut(url)?;
        *slot = match (slot.take(), result) {
            (Some(e), Some((w, h, rgba))) if (w, h) == (e.width, e.height) => Some(ImageEntry { avg_alpha: average_alpha(&rgba), rgba: Arc::new(rgba), ..e }),
            _ => None,
        };
        let e = slot.clone()?;
        self.pending_upload.push(e.clone());
        Some(e)
    }

    /// Start decoding on a worker if that is worth it. The entry has a size but no pixels yet.
    fn start_decoding(&mut self, url: &str, bytes: Vec<u8>) -> Result<ImageEntry, Vec<u8>> {
        let Some(d) = &mut self.decoder else { return Err(bytes) };
        let Some((width, height)) = header_size(&bytes).filter(|(w, h)| *w as u64 * *h as u64 >= BACKGROUND_MIN_PIXELS) else { return Err(bytes) };
        let bytes = Arc::new(bytes);
        let (tx, arrived, name, data) = (d.tx.clone(), d.arrived.clone(), url.to_string(), bytes.clone());
        let job = move |cancel: &Cancel| {
            if !cancel.is_cancelled() {
                // A decoder that panics on a malformed file is a failed decode, not a lost one.
                let result = std::panic::catch_unwind(|| decode(&data)).unwrap_or(None);
                // Counted first: whoever sees the message can then subtract it.
                arrived.fetch_add(1, AcqRel);
                if tx.send((name, result)).is_err() {
                    arrived.fetch_sub(1, AcqRel);
                }
            }
        };
        if d.tasks.spawn(Priority::Visible, job).is_err() {
            // The queue is full: the caller decodes this one itself.
            return Err(Arc::try_unwrap(bytes).unwrap_or_else(|b| (*b).clone()));
        }
        d.waiting.insert(url.to_string(), bytes);
        self.next_id += 1;
        Ok(ImageEntry { id: self.next_id, width, height, rgba: Arc::default(), avg_alpha: 1.0 })
    }

    /// The picture at `url` with its pixels, decoded here and now if need be.
    pub fn get_pixels(&mut self, url: &str, assets: &dyn AssetProvider) -> Option<ImageEntry> {
        let e = self.get(url, assets)?;
        if e.is_decoded() {
            return Some(e);
        }
        let bytes = self.decoder.as_mut().and_then(|d| d.waiting.remove(url))?;
        self.settle(url, decode(&bytes))
    }

    /// The picture at `url`, read the first time it is requested. Failed loads are remembered.
    /// Its size is always known; with [`Images::decode_in_background`] its pixels may follow later.
    pub fn get(&mut self, url: &str, assets: &dyn AssetProvider) -> Option<ImageEntry> {
        if let Some(e) = self.by_url.get(url) {
            return e.clone();
        }
        let bytes = match assets.read(url).map(|b| self.start_decoding(url, b)) {
            Some(Ok(e)) => {
                self.by_url.insert(url.to_string(), Some(e.clone()));
                return Some(e);
            }
            Some(Err(bytes)) => Some(bytes),
            None => None,
        };
        let entry = bytes.and_then(|bytes| decode(&bytes)).map(|(w, h, rgba)| {
            let avg_alpha = average_alpha(&rgba);
            self.next_id += 1;
            ImageEntry { id: self.next_id, width: w, height: h, rgba: Arc::new(rgba), avg_alpha }
        });
        if let Some(e) = &entry {
            self.pending_upload.push(e.clone());
        }
        self.by_url.insert(url.to_string(), entry.clone());
        entry
    }

    pub(crate) fn svg_id(&self, node: u32) -> Option<u32> {
        self.svg_inline.get(&node).map(|(_, _, _, image)| image.id)
    }

    pub(crate) fn remove_svg(&mut self, node: u32) -> Option<u32> {
        let (_, _, _, image) = self.svg_inline.remove(&node)?;
        self.pending_upload.retain(|up| up.id != image.id);
        Some(image.id)
    }

    /// Rasterize an inline `<svg>` subtree at `w`×`h` px (cached by markup + size).
    /// Returns `None` for empty sizes or unparseable markup; failures are not cached.
    pub fn svg(&mut self, node: u32, html: &str, w: u32, h: u32) -> Option<ImageEntry> {
        if w == 0 || h == 0 {
            return None;
        }
        if let Some((prev_html, prev_w, prev_h, entry)) = self.svg_inline.get(&node) {
            if prev_html == html && *prev_w == w && *prev_h == h {
                return Some(entry.clone());
            }
        }
        let (rw, rh, rgba) = rendrix_gfx::svg::rasterize(html.as_bytes(), w.min(2048), h.min(2048))?;
        self.next_id += 1;
        let avg_alpha = average_alpha(&rgba);
        let entry = ImageEntry { id: self.next_id, width: rw, height: rh, rgba: Arc::new(rgba), avg_alpha };
        self.pending_upload.push(entry.clone());
        self.svg_inline.insert(node, (html.to_string(), w, h, entry.clone()));
        Some(entry)
    }

    /// Queue everything decoded so far for upload again (the GPU lost it).
    pub fn restage(&mut self) {
        self.pending_upload = self.by_url.values().flatten().chain(self.svg_inline.values().map(|(_, _, _, e)| e)).filter(|e| e.is_decoded()).cloned().collect();
    }

    /// Number of decoded images waiting for GPU upload.
    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        self.pending_upload.len()
    }

    /// Drain pending uploads oldest first until they hold `budget` bytes, but at least one, so a
    /// picture larger than the budget still gets through.
    pub fn take_uploads(&mut self, budget: usize) -> Vec<ImageEntry> {
        let mut bytes = 0usize;
        let n = self.pending_upload.iter().take_while(|e| {
            let fits = bytes == 0 || bytes + e.rgba.len() <= budget;
            bytes += e.rgba.len();
            fits
        });
        let n = n.count();
        self.pending_upload.drain(..n).collect()
    }
}

/// A picture's size from its header, for formats the `image` crate decodes.
fn header_size(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

pub fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    // SVG first: the `image` crate cannot decode SVG, and probing by content keeps
    // `.svg` files working regardless of extension (data URLs, extensionless routes).
    if rendrix_gfx::svg::is_svg_bytes(bytes) {
        if let Some(raster) = rendrix_gfx::svg::rasterize_at_intrinsic(bytes) {
            return Some(raster);
        }
        // An unparseable SVG falls through to the image decoder (which will fail),
        // so failed loads are still remembered as failures.
    }
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some((w, h, img.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 3, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    }

    #[test]
    fn uploads_drain_bounded_oldest_first() {
        let mut assets = MapAssets::default();
        assets.0.insert("a.png".into(), png_bytes());
        assets.0.insert("b.png".into(), png_bytes());
        let mut imgs = Images::default();
        let a = imgs.get("a.png", &assets).expect("decodes");
        let b = imgs.get("b.png", &assets).expect("decodes");
        assert_ne!(a.id, b.id);
        assert_eq!((a.width, a.height), (2, 3));
        assert_eq!(imgs.pending_count(), 2);
        // Repeat requests share the decode and queue nothing new.
        assert!(imgs.get("a.png", &assets).is_some());
        assert_eq!(imgs.pending_count(), 2);
        // Failed loads are remembered without queueing.
        assert!(imgs.get("missing.png", &assets).is_none());
        assert_eq!(imgs.pending_count(), 2);
        let one = imgs.take_uploads(1);
        assert_eq!(one.len(), 1, "one always goes through");
        assert_eq!(one[0].id, a.id, "oldest first");
        assert_eq!(imgs.pending_count(), 1);
        let rest = imgs.take_uploads(usize::MAX);
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].id, b.id);
        assert_eq!(imgs.pending_count(), 0);
        // 24 bytes each: two fit into 50, a third does not.
        for name in ["c.png", "d.png", "e.png"] {
            assets.0.insert(name.into(), png_bytes());
            imgs.get(name, &assets);
        }
        assert_eq!(imgs.take_uploads(50).len(), 2);
        assert_eq!(imgs.take_uploads(50).len(), 1);
        assert!(imgs.take_uploads(50).is_empty());
    }

    fn big_png(seed: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(128, 96, |x, y| image::Rgba([x as u8 ^ seed, y as u8, seed, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        png
    }

    fn collect_all(imgs: &mut Images) -> Collected {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut all = Collected::default();
        while imgs.decoding() > 0 {
            let c = imgs.collect();
            all.decoded += c.decoded;
            all.broken += c.broken;
            assert!(std::time::Instant::now() < end, "decoding never finished");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        all
    }

    #[test]
    fn background_decoding_ends_with_the_same_pictures() {
        let mut assets = MapAssets::default();
        for i in 0..20u8 {
            assets.0.insert(format!("{i}.png"), big_png(i));
        }
        assets.0.insert("small.png".into(), png_bytes());
        let mut broken = big_png(1);
        broken.truncate(broken.len() / 2);
        assets.0.insert("broken.png".into(), broken);
        let (mut now, mut later) = (Images::default(), Images::default());
        later.decode_in_background();
        for i in 0..20 {
            let e = later.get(&format!("{i}.png"), &assets).expect("the size comes from the header");
            assert_eq!((e.width, e.height), (128, 96));
        }
        assert!(later.get("small.png", &assets).unwrap().is_decoded(), "not worth a thread");
        let promised = later.get("broken.png", &assets).is_some();
        let done = collect_all(&mut later);
        assert_eq!(done, Collected { decoded: 20, broken: promised as usize });
        assert!(!later.has_arrivals());
        assert!(later.get("broken.png", &assets).is_none());
        let mut ids: Vec<u32> = later.take_uploads(usize::MAX).iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 21, "each picture is uploaded once");
        for i in 0..20 {
            let url = format!("{i}.png");
            assert_eq!(now.get(&url, &assets).unwrap().rgba, later.get(&url, &assets).unwrap().rgba);
        }
    }

    #[test]
    fn pixels_can_be_had_before_the_worker_delivers() {
        let mut assets = MapAssets::default();
        for i in 0..40u8 {
            assets.0.insert(format!("{i}.png"), big_png(i));
        }
        let mut imgs = Images::default();
        imgs.decode_in_background();
        for i in 0..40 {
            imgs.get(&format!("{i}.png"), &assets);
        }
        let e = imgs.get_pixels("39.png", &assets).unwrap();
        assert!(e.is_decoded());
        let done = collect_all(&mut imgs);
        // Its late result is ignored: nothing is uploaded twice.
        std::thread::sleep(std::time::Duration::from_millis(20));
        imgs.collect();
        assert!(done.decoded <= 39);
        assert_eq!(imgs.take_uploads(usize::MAX).len(), 40);
    }

    #[test]
    fn dropping_the_store_abandons_its_decodes() {
        let mut assets = MapAssets::default();
        for i in 0..200u8 {
            assets.0.insert(format!("{i}.png"), big_png(i));
        }
        for _ in 0..5 {
            let mut imgs = Images::default();
            imgs.decode_in_background();
            for i in 0..200 {
                imgs.get(&format!("{i}.png"), &assets);
            }
        }
    }
}
