//! CSS that used to be ignored: mixed-unit min()/max()/clamp(), text-wrap balance/pretty,
//! filter: drop-shadow(), border-collapse and border-spacing.

use rendrix_core::{Engine, MapAssets};
use rendrix_dom::Document;
use rendrix_gfx::{GpuContext, Renderer, TextSystem};

fn engine(html: &str, css: &str, w: f32, h: f32) -> Engine {
    let src = format!("<html><head><style>{css}</style></head><body>{html}</body></html>");
    let mut e = Engine::with_document(Document::parse(&src), Box::new(MapAssets::default()));
    e.set_viewport(w, h, 1.0);
    e.update(0.0);
    e
}

fn by_id(e: &Engine, id: &str) -> u32 {
    e.doc.get_element_by_id(id).unwrap_or_else(|| panic!("no #{id}"))
}

fn rect(e: &mut Engine, id: &str) -> [f32; 4] {
    e.ensure_layout();
    let n = by_id(e, id);
    e.element_rect(n).unwrap_or_else(|| panic!("#{id} has no box"))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1.0
}

#[test]
fn mixed_min_max_clamp_resolve_against_the_containing_block() {
    let html = r#"<div id="wide" style="width:800px"><div id="a" style="width:min(100%, 300px);height:10px"></div><div id="b" style="width:max(50%, 500px);height:10px"></div><div id="c" style="width:clamp(200px, 50%, 350px);height:10px;padding-left:max(5%, 10px)"></div></div>
                  <div id="narrow" style="width:240px"><div id="a2" style="width:min(100%, 300px);height:10px"></div><div id="c2" style="width:clamp(200px, 50%, 350px);height:10px"></div></div>"#;
    let mut e = engine(html, "body { margin: 0 } * { box-sizing: content-box }", 1000.0, 400.0);
    assert!(near(rect(&mut e, "a")[2], 300.0), "{:?}", rect(&mut e, "a"));
    assert!(near(rect(&mut e, "b")[2], 500.0));
    let c = rect(&mut e, "c");
    assert!(near(c[2], 350.0 + 40.0), "clamp hits the ceiling, padding is 5% of 800: {c:?}");
    assert!(near(rect(&mut e, "a2")[2], 240.0), "min() picks the percentage in a narrow parent");
    assert!(near(rect(&mut e, "c2")[2], 200.0), "clamp() floor");
}

#[test]
fn border_collapse_shares_cell_borders() {
    let table = |collapse: &str| {
        format!(
            r#"<table id="t" style="border:2px solid black;border-collapse:{collapse}"><tr><td id="a">a</td><td id="b">b</td></tr><tr><td id="c">c</td><td id="d">d</td></tr></table>"#
        )
    };
    let css = "body { margin: 0; font: 14px sans-serif } td { border: 1px solid red; padding: 0; width: 40px; height: 20px; box-sizing: border-box }";
    let mut sep = engine(&table("separate"), css, 400.0, 300.0);
    let (a, b, c) = (rect(&mut sep, "a"), rect(&mut sep, "b"), rect(&mut sep, "c"));
    assert!(near(b[0] - a[0], 40.0) && near(c[1] - a[1], 20.0), "separate: cells side by side, borders doubled: {a:?} {b:?} {c:?}");
    assert!(near(a[0], 2.0), "inside the table border");

    let mut col = engine(&table("collapse"), css, 400.0, 300.0);
    let (a, b, c, d, t) = (rect(&mut col, "a"), rect(&mut col, "b"), rect(&mut col, "c"), rect(&mut col, "d"), rect(&mut col, "t"));
    assert!(near(a[0] + a[2] - b[0], 1.0), "neighbours overlap by the shared 1px border: {a:?} {b:?}");
    assert!(near(a[1] + a[3] - c[1], 1.0), "rows overlap by the shared 1px border: {a:?} {c:?}");
    assert!(near(a[0], 1.0) && near(a[1], 1.0), "the first cell's border sits on the table's: {a:?}");
    assert!(near(d[0] + d[2], t[2] - 1.0), "the last cell reaches over the table's right border: {d:?} {t:?}");
}

#[test]
fn auto_table_columns_follow_their_content() {
    // Min-content of a word is the word, not one glyph: auto columns used to come out equal
    // (each as wide as the widest cell) and overflow the shrink-to-fit table.
    let html = r#"<table id="t"><tr><td id="a">Studio</td><td id="b">5</td><td id="c">$40</td></tr></table>"#;
    let mut e = engine(html, "body { margin: 0; font: 14px sans-serif } td { padding: 6px 12px }", 400.0, 300.0);
    let (t, a, b, c) = (rect(&mut e, "t"), rect(&mut e, "a"), rect(&mut e, "b"), rect(&mut e, "c"));
    assert!(b[2] < a[2] - 10.0 && b[2] < c[2], "the narrow column stays narrow: {a:?} {b:?} {c:?}");
    assert!(near(c[0] + c[2], t[2]), "the columns add up to the table: {c:?} {t:?}");
    let mut e = engine(r#"<div id="g" style="display:grid;grid-template-columns:auto;width:min-content"><span id="w">Studio</span></div>"#, "body { margin: 0; font: 14px sans-serif }", 400.0, 300.0);
    let (g, w) = (rect(&mut e, "g"), rect(&mut e, "w"));
    assert!(g[2] > 30.0 && w[3] < 25.0, "a word is not broken into letters at min-content: {g:?} {w:?}");
}

#[test]
fn border_spacing_separates_cells_and_edges() {
    let html = r#"<table id="t" style="border-spacing:6px 4px"><tr><td id="a">a</td><td id="b">b</td></tr><tr><td id="c">c</td><td>d</td></tr></table>"#;
    let mut e = engine(html, "body { margin: 0; font: 14px sans-serif } td { padding: 0; width: 40px; height: 20px }", 400.0, 300.0);
    let (a, b, c) = (rect(&mut e, "a"), rect(&mut e, "b"), rect(&mut e, "c"));
    assert!(near(a[0], 6.0) && near(a[1], 4.0), "spacing at the table edge: {a:?}");
    assert!(near(b[0] - (a[0] + a[2]), 6.0), "horizontal spacing: {a:?} {b:?}");
    assert!(near(c[1] - (a[1] + a[3]), 4.0), "vertical spacing: {a:?} {c:?}");
}

/// Render an engine frame headlessly; `None` when no GPU adapter is present.
fn render_frame(e: &Engine) -> Option<Vec<u8>> {
    let ctx = GpuContext::headless().ok()?;
    let mut r = Renderer::new(ctx.device, ctx.queue, wgpu::TextureFormat::Rgba8Unorm);
    let list = e.display_list().clone();
    let (w, h) = (list.width as u32, list.height as u32);
    let mut t = TextSystem::new();
    Some(r.render_to_rgba(&list, &mut t, (w, h), 1.0))
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

#[test]
fn drop_shadow_paints_the_shape_offset_beneath_it() {
    // A blue disc (rounded box) with a hard red shadow 20px down and right.
    let html = r#"<div style="position:absolute;left:20px;top:20px;width:40px;height:40px;border-radius:50%;background:rgb(0,0,255);filter:drop-shadow(20px 20px 0 rgb(255,0,0))"></div>"#;
    let mut e = engine(html, "body { margin: 0; background: white }", 120.0, 120.0);
    e.update(0.0);
    let Some(img) = render_frame(&e) else { return };
    let w = 120;
    assert_eq!(&px(&img, w, 40, 40)[..3], &[0, 0, 255], "the content stays on top");
    assert_eq!(&px(&img, w, 70, 70)[..3], &[255, 0, 0], "the shadow is offset by 20px");
    assert_eq!(&px(&img, w, 62, 22)[..3], &[255, 255, 255], "outside both");
    // The shadow follows the shape's alpha, not its box: the disc's corner area stays clear.
    assert_eq!(&px(&img, w, 77, 77)[..3], &[255, 255, 255], "shadow of a disc is a disc");
}

#[test]
fn drop_shadow_blur_softens_the_edge() {
    let html = r#"<div style="position:absolute;left:20px;top:20px;width:40px;height:40px;background:rgb(0,0,0);filter:drop-shadow(0 30px 8px rgb(255,0,0))"></div>"#;
    let mut e = engine(html, "body { margin: 0; background: white }", 120.0, 120.0);
    e.update(0.0);
    let Some(img) = render_frame(&e) else { return };
    let w = 120;
    let deep = px(&img, w, 40, 80); // well inside the shadow
    let edge = px(&img, w, 40, 92); // near its lower edge (box ends at 90)
    assert!(deep[0] > 230 && deep[1] < 40, "solid inside: {deep:?}");
    assert!(edge[1] > 60 && edge[1] < 250, "a soft transition at the edge: {edge:?}");
}

#[test]
fn drop_shadow_is_parsed_and_serialized() {
    let html = r#"<div id="d" style="filter: drop-shadow(2px 4px 6px red) blur(1px)"></div>"#;
    let e = engine(html, "", 100.0, 100.0);
    let v = e.computed_value(by_id(&e, "d"), "filter");
    assert_eq!(v, "drop-shadow(rgba(255, 0, 0, 1) 2px 4px 6px) blur(1px)");
}

