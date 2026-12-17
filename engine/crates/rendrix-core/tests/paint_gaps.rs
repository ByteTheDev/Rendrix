//! Engine integration tests for the SVG + paint gaps subset: inline/file SVG raster,
//! `filter`, `clip-path`, `text-shadow`, `mask-image`, `backdrop-filter`, group opacity,
//! and `position: sticky`. GPU pixel tests skip gracefully when no adapter is present
//! (same pattern as `rendrix-gfx`'s own renderer tests).

use rendrix_core::{Engine, MapAssets};
use rendrix_dom::Document;
use rendrix_gfx::{DisplayList, GpuContext, Item, Renderer, TextSystem};

fn engine(html: &str, css: &str, w: f32, h: f32) -> Engine {
    let src = format!("<html><head><style>{css}</style></head><body>{html}</body></html>");
    let mut e = Engine::with_document(Document::parse(&src), Box::new(MapAssets::default()));
    e.set_viewport(w, h, 1.0);
    e.update(0.0);
    e
}

fn engine_with_assets(html: &str, css: &str, assets: MapAssets) -> Engine {
    let src = format!("<html><head><style>{css}</style></head><body>{html}</body></html>");
    let mut e = Engine::with_document(Document::parse(&src), Box::new(assets));
    e.set_viewport(400.0, 300.0, 1.0);
    e.update(0.0);
    e
}

fn by_id(e: &Engine, id: &str) -> u32 {
    e.doc.get_element_by_id(id).unwrap_or_else(|| panic!("no #{id}"))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1.0
}

/// Render an engine frame headlessly; `None` when no GPU adapter is present.
fn render_frame(e: &Engine) -> Option<Vec<u8>> {
    let ctx = GpuContext::headless().ok()?;
    let mut r = Renderer::new(ctx.device, ctx.queue, wgpu::TextureFormat::Rgba8Unorm);
    // Upload decoded images (SVG rasters land here through the same path as PNGs).
    for up in e.take_image_uploads() {
        r.upload_image_as(up.id, &up.rgba, up.width, up.height);
    }
    let list = e.display_list().clone();
    let (w, h) = (list.width as u32, list.height as u32);
    let mut t = TextSystem::new();
    Some(r.render_to_rgba(&list, &mut t, (w, h), 1.0))
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

fn has_marker(list: &DisplayList, name: &str) -> bool {
    list.items.iter().any(|i| match (i, name) {
        (Item::PushFilter(_), "filter") => true,
        (Item::PopFilter, "filter") => true,
        (Item::PushBackdrop(_), "backdrop") => true,
        (Item::PopBackdrop, "backdrop") => true,
        (Item::PushEllipseClip { .. }, "ellipse") => true,
        (Item::PushOpacity(_), "opacity") => true,
        (Item::PushLayer(_), "layer") | (Item::PopLayer, "layer") => true,
        _ => false,
    })
}

const RED_SVG: &[u8] = br##"<svg width="40" height="20"><rect x="0" y="0" width="40" height="20" fill="#ff0000"/><circle cx="30" cy="10" r="6" fill="rgb(0,0,255)"/></svg>"##;

fn svg_available() -> bool {
    rendrix_gfx::svg::rasterize_at_intrinsic(RED_SVG).is_some()
}

// ---- SVG ----------------------------------------------------------------------------

#[test]
fn svg_file_img_has_intrinsic_size_and_paints_image() {
    if !svg_available() {
        eprintln!("svg rasterizer unavailable, skipping");
        return;
    }
    let mut assets = MapAssets::default();
    assets.0.insert("r.svg".into(), RED_SVG.to_vec());
    let e = engine_with_assets(r#"<img id="i" src="r.svg">"#, "body{margin:0}", assets);
    let r = e.element_rect(by_id(&e, "i")).expect("img has a box");
    assert!(near(r[2], 40.0) && near(r[3], 20.0), "intrinsic SVG size: {r:?}");
    assert!(e.display_list().items.iter().any(|i| matches!(i, Item::Image(_))), "svg paints as an image quad");
    // Pixel: the rasterized upload is red on the left, blue at the circle.
    let Some(img) = render_frame(&e) else { eprintln!("no GPU adapter, skipping"); return };
    assert_eq!(px(&img, 400, 4, 4), [255, 0, 0, 255]);
    let c = px(&img, 400, 30, 10);
    assert!(c[2] > 200 && c[0] < 60, "circle paints blue: {c:?}");
}

#[test]
fn svg_viewbox_only_sizes_from_viewbox() {
    if !svg_available() {
        eprintln!("svg rasterizer unavailable, skipping");
        return;
    }
    let vb = br##"<svg viewBox="0 0 100 50"><rect x="0" y="0" width="100" height="50" fill="green"/></svg>"##;
    let (w, h) = rendrix_gfx::svg::intrinsic_size(vb).expect("viewBox intrinsic size");
    assert_eq!((w, h), (100, 50));
}

#[test]
fn inline_svg_paints_textured_quad() {
    if !svg_available() {
        eprintln!("svg rasterizer unavailable, skipping");
        return;
    }
    let e = engine(
        r##"<svg id="s" width="40" height="20"><rect x="0" y="0" width="40" height="20" fill="#00ff00"/></svg>"##,
        "body{margin:0} #s{display:block;width:40px;height:20px}",
        400.0,
        300.0,
    );
    let images: Vec<_> = e.display_list().items.iter().filter_map(|i| if let Item::Image(im) = i { Some(im) } else { None }).collect();
    assert_eq!(images.len(), 1, "inline svg composites as one textured quad");
    assert!(near(images[0].rect[2], 40.0) && near(images[0].rect[3], 20.0), "{:?}", images[0].rect);
    let Some(img) = render_frame(&e) else { eprintln!("no GPU adapter, skipping"); return };
    assert_eq!(px(&img, 400, 4, 4), [0, 255, 0, 255]);
}

// ---- filter -------------------------------------------------------------------------

#[test]
fn filter_metadata_and_display_list_markers() {
    let e = engine(r#"<div id="a"></div>"#, "body{margin:0} #a{width:50px;height:50px;filter:blur(3px) brightness(0.5)}", 400.0, 300.0);
    let a = by_id(&e, "a");
    assert_eq!(e.computed_value(a, "filter"), "blur(3px) brightness(0.5)");
    // Blur needs an offscreen pass, so paint emits a layer rather than per-instance markers.
    assert!(has_marker(e.display_list(), "layer"));
    // Identity-only filters parse but emit no markers (fast path).
    let e2 = engine(r#"<div id="b"></div>"#, "body{margin:0} #b{width:50px;height:50px;filter:brightness(1)}", 400.0, 300.0);
    assert_eq!(e2.computed_value(by_id(&e2, "b"), "filter"), "brightness(1)");
    assert!(!has_marker(e2.display_list(), "filter"));
}

#[test]
fn filter_brightness_darkens_and_grayscale_desaturates() {
    let e = engine(
        r#"<div id="a"></div><div id="b"></div>"#,
        "body{margin:0} div{width:40px;height:40px} #a{background:#ff0000;filter:brightness(0.5)} #b{position:absolute;top:50px;background:#ff0000;filter:grayscale(1)}",
        200.0,
        200.0,
    );
    let Some(img) = render_frame(&e) else { eprintln!("no GPU adapter, skipping"); return };
    let dark = px(&img, 200, 20, 20);
    assert!(dark[0] > 110 && dark[0] < 145 && dark[1] < 10 && dark[2] < 10, "half brightness red: {dark:?}");
    let gray = px(&img, 200, 20, 70);
    // luma(1,0,0) ≈ 0.2126 → ~54.
    assert!((gray[0] as i32 - 54).abs() < 6 && (gray[1] as i32 - gray[0] as i32).abs() < 3 && (gray[2] as i32 - gray[0] as i32).abs() < 3, "grayscale red: {gray:?}");
}

#[test]
fn filter_blur_softens_edges() {
    let e = engine(
        r#"<div id="a"></div>"#,
        "body{margin:0} #a{position:absolute;left:10px;top:10px;width:40px;height:40px;background:#ff0000;filter:blur(6px)}",
        200.0,
        200.0,
    );
    // A blur filter isolates the subtree into an offscreen layer; one rect inside it.
    assert!(has_marker(e.display_list(), "layer"));
    assert_eq!(e.display_list().items.iter().filter(|i| matches!(i, Item::Rect(_))).count(), 1);
    let Some(img) = render_frame(&e) else { eprintln!("no GPU adapter, skipping"); return };
    assert_eq!(px(&img, 200, 30, 30), [255, 0, 0, 255], "interior stays solid");
    // True 5x5 Gaussian sampling: a soft halo bleeds several pixels past the box edge
    // and fades gradually, instead of the old centre + 4 offset copies.
    let halo = px(&img, 200, 8, 30);
    assert!(halo[0] > 240 && halo[1] > 100 && halo[1] < 230 && halo[2] == halo[1], "halo bleeds onto white: {halo:?}");
    let far = px(&img, 200, 4, 30);
    assert!(far[1] > 200 && far[1] < 255, "fades gradually past the box: {far:?}");
}

// ---- clip-path ----------------------------------------------------------------------

#[test]
fn clip_path_inset_and_circle_clip() {
    let e = engine(
        r#"<div id="a"></div><div id="b"></div>"#,
        "body{margin:0} div{width:40px;height:40px} #a{background:#00ff00;clip-path:inset(0 20px 0 0)} #b{position:absolute;top:50px;background:#ff0000;clip-path:circle(10px at 20px 20px)}",
        200.0,
        200.0,
    );
    let a = by_id(&e, "a");
    assert_eq!(e.computed_value(a, "clip-path"), "inset(0px, 20px, 0px, 0px)");
    let Some(img) = render_frame(&e) else { eprintln!("no GPU adapter, skipping"); return };
    assert_eq!(px(&img, 200, 10, 20), [0, 255, 0, 255], "inside the inset");
    assert_eq!(px(&img, 200, 30, 20), [255, 255, 255, 255], "right 20px clipped away");
    assert_eq!(px(&img, 200, 20, 70), [255, 0, 0, 255], "circle centre paints");
    assert_eq!(px(&img, 200, 2, 52), [255, 255, 255, 255], "circle corner clipped");
}

// ---- text-shadow --------------------------------------------------------------------

#[test]
fn text_shadow_emits_offset_copy() {
    let e = engine(
        r#"<div id="a">Hi</div>"#,
        "body{margin:0} #a{font-size:20px;color:#000000;text-shadow:2px 0px #ff0000}",
        200.0,
        100.0,
    );
    let a = by_id(&e, "a");
    assert_eq!(e.computed_value(a, "text-shadow"), "2px 0px 0px rgb(255, 0, 0)");
    let texts: Vec<_> = e.display_list().items.iter().filter_map(|i| if let Item::Text(t) = i { Some(t) } else { None }).collect();
    assert_eq!(texts.len(), 2, "shadow copy beneath the main text, got {}", texts.len());
    // Emission order is back-to-front: the shadow copy first, then the main text.
    assert!(near(texts[1].x + 2.0, texts[0].x) && near(texts[0].y, texts[1].y), "shadow offset by (2, 0)");
    let shadow_runs = &texts[0].content.runs;
    assert!(shadow_runs.iter().all(|r| r.style.color == rendrix_css::Color::from_u8(255, 0, 0, 1.0)));
}

// ---- mask / backdrop ----------------------------------------------------------------

fn gray_png(gray: u8, alpha: u8) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([gray, gray, gray, alpha]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

/// A 4x4 mask that is a quarter opaque on its left half and fully opaque on its right.
fn split_alpha_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(4, 4, |x, _| if x < 2 { image::Rgba([255, 255, 255, 64]) } else { image::Rgba([255, 255, 255, 255]) });
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

#[test]
fn mask_image_fills_the_layer_mask_slot() {
    let mut assets = MapAssets::default();
    assets.0.insert("half.png".into(), gray_png(255, 128));
    let e = engine_with_assets(
        r#"<div id="a"></div>"#,
        "body{margin:0} div{width:40px;height:40px;background:#ff0000} #a{mask-image:url(half.png)}",
        assets,
    );
    let mask_id = u64::from(e.image_entry("half.png").expect("mask asset decoded").id);
    let layers: Vec<&rendrix_gfx::LayerInfo> = e
        .display_list()
        .items
        .iter()
        .filter_map(|i| if let Item::PushLayer(l) = i { Some(l) } else { None })
        .collect();
    let layer = layers.first().expect("a mask forces an offscreen layer");
    let mask = layer.mask.expect("the layer carries the mask");
    assert_eq!(mask.image, mask_id, "the mask samples the mask image");
    assert_eq!(mask.rect, [0.0, 0.0, 40.0, 40.0], "the mask covers the border box");
    // The average-alpha approximation is gone: no uniform opacity stands in for the mask.
    let ops = e.display_list().items.iter().any(|i| matches!(i, Item::PushOpacity(_)));
    assert!(!ops, "a mask is not an opacity marker");
}

#[test]
fn a_spatially_varying_mask_varies_across_the_box() {
    let mut assets = MapAssets::default();
    assets.0.insert("split.png".into(), split_alpha_png());
    assets.0.insert("full.png".into(), gray_png(255, 255));
    let e = engine_with_assets(
        r#"<div id="a"></div><div id="b"></div>"#,
        "body{margin:0} div{width:40px;height:40px;background:#ff0000} #a{mask-image:url(split.png)} #b{position:absolute;top:50px;mask-image:url(full.png)}",
        assets,
    );
    let Some(img) = render_frame(&e) else { eprintln!("no GPU adapter, skipping"); return };
    // The left half of the mask is a quarter opaque, the right half fully opaque: the same
    // red box paints two different colours instead of one averaged alpha.
    let left = px(&img, 400, 6, 20);
    let right = px(&img, 400, 34, 20);
    assert!(left[0] > 240 && (left[1] as i32 - 191).abs() < 16, "left half is a quarter opaque over white: {left:?}");
    assert_eq!(right, [255, 0, 0, 255], "right half is fully opaque red: {right:?}");
    assert_eq!(px(&img, 400, 20, 70), [255, 0, 0, 255], "an opaque mask keeps full red");
}

#[test]
fn backdrop_filter_blurs_what_is_behind() {
    let html = r#"<div id="l"></div><div id="r"></div><div id="fg"></div>"#;
    let css = "body{margin:0} #l{position:absolute;left:0;top:0;width:50px;height:100px;background:#000} #r{position:absolute;left:50px;top:0;width:50px;height:100px;background:#fff} #fg{position:absolute;left:0;top:0;width:100px;height:100px;background:rgba(0,0,255,0.2);backdrop-filter:blur(8px)}";
    let e = engine(html, css, 200.0, 200.0);
    assert!(has_marker(e.display_list(), "layer"));
    let fg = by_id(&e, "fg");
    assert_eq!(e.computed_value(fg, "backdrop-filter"), "blur(8px)");
    // Without the offscreen backdrop pass the black/white edge under the overlay is razor sharp.
    let css2 = css.replace(";backdrop-filter:blur(8px)", "");
    let plain = engine(html, &css2, 200.0, 200.0);
    let (Some(a), Some(b)) = (render_frame(&e), render_frame(&plain)) else { eprintln!("no GPU adapter, skipping"); return };
    let blurred = px(&a, 200, 50, 50);
    let sharp = px(&b, 200, 50, 50);
    assert!(blurred != sharp, "backdrop edge was blurred: {blurred:?} vs {sharp:?}");
    assert!(blurred[0] > 30 && blurred[0] < 220, "edge is grey after blur: {blurred:?}");
}

// ---- group opacity ------------------------------------------------------------------

#[test]
fn nested_opacity_multiplies_as_group() {
    let e = engine(
        r#"<div id="p"><div id="c"></div></div>"#,
        "body{margin:0} #p{width:40px;height:40px;opacity:0.5} #c{width:40px;height:40px;background:#ff0000;opacity:0.5}",
        200.0,
        200.0,
    );
    let group_layers = e
        .display_list()
        .items
        .iter()
        .filter(|i| matches!(i, Item::PushLayer(info) if (info.opacity - 0.5).abs() < 0.01))
        .count();
    assert_eq!(group_layers, 2, "both translucent boxes must use isolated group layers");
    let Some(img) = render_frame(&e) else { eprintln!("no GPU adapter, skipping"); return };
    let c = px(&img, 200, 20, 20);
    // 0.5 * 0.5 = 0.25 red over white → (255, 191, 191).
    assert_eq!(c[0], 255);
    assert!((c[1] as i32 - 191).abs() < 4 && (c[2] as i32 - 191).abs() < 4, "group opacity 0.25: {c:?}");
}

// ---- sticky -------------------------------------------------------------------------

#[test]
fn sticky_clamps_inside_scrollport() {
    let mut e = engine(
        r#"<div id="s"><div id="pad"></div><div id="stick">H</div><div id="tall"></div></div>"#,
        "body{margin:0} #s{width:200px;height:100px;overflow:auto} #pad{height:60px} #stick{height:20px;background:#eee;position:sticky;top:10px} #tall{height:500px}",
        400.0,
        300.0,
    );
    let stick = by_id(&e, "stick");
    // Flow position (below the 60px pad): above the stick threshold, so unstuck.
    let y0 = e.element_rect(stick).unwrap()[1];
    assert!(near(y0, 60.0), "unstuck: relative position, got {y0}");
    assert!(e.scroll_by(50.0, 80.0, 0.0, 100.0));
    e.update(0.1);
    let y1 = e.element_rect(stick).unwrap()[1];
    // Content scrolled 100px; the header sticks 10px below the scrollport top.
    let port_top = e.element_rect(by_id(&e, "s")).unwrap()[1];
    assert!(near(y1, port_top + 10.0), "stuck at top:10px, got {y1} (port {port_top})");
    assert!(near(e.get_scroll(by_id(&e, "s")).1, 100.0));
}

// ---- fast path ----------------------------------------------------------------------

#[test]
fn unused_features_add_no_markers_or_batches() {
    let e = engine(r#"<div id="a"></div>"#, "body{margin:0} #a{width:40px;height:40px;background:#123456}", 200.0, 200.0);
    assert!(!has_marker(e.display_list(), "filter"));
    assert!(!has_marker(e.display_list(), "backdrop"));
    assert!(!has_marker(e.display_list(), "ellipse"));
    assert!(e.display_list().items.iter().all(|i| !matches!(i, Item::PushFilter(_) | Item::PopFilter | Item::PushBackdrop(_) | Item::PopBackdrop | Item::PushEllipseClip { .. })));
}

/// `align-items: baseline` on a grid used to run Taffy's unfinished baseline shim, which blew
/// the row up to hundreds of pixels and pushed everything after it off screen.
#[test]
fn grid_align_items_baseline_keeps_rows_tight() {
    let e = engine(
        r#"<div id="g"><span id="d"></span><span id="t">Deploy promoted</span><span>2m</span></div><p id="after">after</p>"#,
        "#g { display: grid; grid-template-columns: 8px minmax(0, 1fr) auto; align-items: baseline; gap: 12px; width: 300px; } #d { width: 7px; height: 7px; } body { margin: 0; font-size: 14px; }",
        400.0,
        300.0,
    );
    let g = e.element_rect(by_id(&e, "g")).unwrap();
    assert!(g[3] < 30.0, "the grid row is one line tall, got {}", g[3]);
    let after = e.element_rect(by_id(&e, "after")).unwrap();
    assert!(after[1] < 60.0, "content after the grid stays in view, got y={}", after[1]);
}

/// A one-sided border (wider on one side than the opposite) paints in its own colour, not the
/// top colour: the per-side weights must account for the inner box's offset.
#[test]
fn single_side_border_keeps_its_colour() {
    let e = engine(
        r#"<div style="border-left:6px solid red;padding-left:8px">x</div><div style="border-top:6px solid blue;margin-top:10px">y</div>"#,
        "body { margin: 8px; }",
        200.0,
        100.0,
    );
    let Some(img) = render_frame(&e) else { return };
    let left = px(&img, 200, 10, 16);
    assert!(left[0] > 200 && left[1] < 40 && left[2] < 40, "left border is red: {left:?}");
    let top = px(&img, 200, 100, 41);
    assert!(top[2] > 200 && top[0] < 40, "top border is blue: {top:?}");
}

/// `aspect-ratio` on an item stretched across a column flexbox takes its height from the
/// stretched width (it used to collapse to its content height, i.e. zero for an empty box).
#[test]
fn aspect_ratio_in_column_flex_uses_stretched_width() {
    let e = engine(
        r#"<div id="col"><div id="sq"></div><span>caption</span></div>"#,
        "body { margin: 0; } #col { display: flex; flex-direction: column; width: 120px; } #sq { aspect-ratio: 1; background: red; }",
        400.0,
        300.0,
    );
    let r = e.element_rect(by_id(&e, "sq")).unwrap();
    assert!(near(r[2], 120.0) && near(r[3], 120.0), "square follows the stretched width: {r:?}");
}

/// Focusing a control dirties every ancestor (`:focus-within`), so the incremental box patch
/// rebuilds from the root. A node appended elsewhere in the same frame used to be built but
/// never laid out: layout's dirty hint named only the unit root, and the sync fast path reused
/// the unchanged ancestors above the new box without descending to it.
#[test]
fn append_after_focus_in_same_frame_is_laid_out() {
    let mut e = engine(r#"<div><div id="l" style="overflow:auto;height:30px">list</div><input id="i"></div><div id="b"></div>"#, "body { margin: 0; }", 300.0, 140.0);
    let (l, i, b) = (by_id(&e, "l"), by_id(&e, "i"), by_id(&e, "b"));
    e.ensure_layout();
    e.set_scroll(l, 0.0, 1e6);
    e.doc.set_focus(Some(i));
    let p = e.doc.create_element("p");
    let t = e.doc.create_text("after");
    e.doc.append_child(p, t).unwrap();
    e.doc.append_child(b, p).unwrap();
    e.update(0.1);
    let r = e.element_rect(p).expect("the appended paragraph has a box");
    assert!(r[3] > 10.0, "and a real height: {r:?}");
}

#[test]
fn max_width_flex_column_children_resolve_percent_against_it() {
    // A centred `max-width` column inside a block inside a flex container (an editor page in an
    // app shell). Block content sizing first lays the column out with no known width; the final
    // pass at the clamped width used to reuse that layout, leaving `width: 100%` children at the
    // shell's width. Fixed in the vendored Taffy cache (engine/vendor/taffy/RENDRIX-PATCHES.md).
    let text = "Most of the software I love has one thing in common: it waits for me. It does not ping.";
    let mut e = engine(
        &format!(r#"<div style="display:flex;flex-direction:column;height:60px;width:500px"><div><div id="m" style="max-width:300px;margin:0 auto;display:flex;flex-direction:column"><textarea id="t" style="box-sizing:border-box;width:100%;height:40px">{text}</textarea><div id="d" style="width:100%">{text}</div></div></div></div>"#),
        "body { margin: 0; font: 14px sans-serif }",
        600.0,
        300.0,
    );
    e.ensure_layout();
    let m = e.element_rect(by_id(&e, "m")).unwrap();
    assert!(near(m[0], 100.0) && near(m[2], 300.0), "the column is centred and clamped: {m:?}");
    for id in ["t", "d"] {
        let r = e.element_rect(by_id(&e, id)).unwrap();
        assert!(near(r[0], 100.0) && near(r[2], 300.0), "#{id} fills the 300px column: {r:?}");
    }
}
