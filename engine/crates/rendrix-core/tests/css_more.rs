//! More CSS that used to be ignored: math functions, mixed min()/max() nested in calc() and
//! in grid tracks, light-dark(), @property, attr() in any property, resize and friends.

use rendrix_core::{Engine, MapAssets};
use rendrix_dom::Document;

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
fn math_functions_size_boxes() {
    let html = r#"<div id="a" style="width:round(up, 101px, 25px);height:calc(10px * pow(2, 3))"></div>
                  <div id="b" style="width:calc(200px * sin(30deg));height:hypot(6px, 8px)"></div>
                  <div id="o" style="width:10px;height:10px;opacity:calc(1 / 4)"></div>"#;
    let mut e = engine(html, "body { margin: 0 }", 800.0, 600.0);
    let a = rect(&mut e, "a");
    assert!(near(a[2], 125.0) && near(a[3], 80.0), "{a:?}");
    let b = rect(&mut e, "b");
    assert!(near(b[2], 100.0) && near(b[3], 10.0), "{b:?}");
}

#[test]
fn mixed_min_max_inside_calc_and_grid_tracks() {
    let html = r#"<div style="width:800px"><div id="w" style="height:10px;width:calc(min(100%, 500px) - 40px)"></div></div>
                  <div style="width:300px"><div id="n" style="height:10px;width:calc(min(100%, 500px) - 40px)"></div></div>
                  <div id="g" style="display:grid;width:600px;grid-template-columns:min(100%, 200px) calc(50% - 20px) 1fr"><i id="c1"></i><i id="c2"></i><i id="c3"></i></div>
                  <div id="g2" style="display:grid;width:300px;grid-template-columns:repeat(2, clamp(100px, 25%, 400px)) minmax(0, 1fr)"><i id="d1"></i><i id="d2"></i><i id="d3"></i></div>"#;
    let mut e = engine(html, "body { margin: 0 } i { display: block; height: 10px }", 1000.0, 600.0);
    assert!(near(rect(&mut e, "w")[2], 460.0), "{:?}", rect(&mut e, "w"));
    assert!(near(rect(&mut e, "n")[2], 260.0), "{:?}", rect(&mut e, "n"));
    let (c1, c2, c3) = (rect(&mut e, "c1"), rect(&mut e, "c2"), rect(&mut e, "c3"));
    assert!(near(c1[2], 200.0) && near(c2[2], 280.0) && near(c3[2], 120.0), "{c1:?} {c2:?} {c3:?}");
    let (d1, d2, d3) = (rect(&mut e, "d1"), rect(&mut e, "d2"), rect(&mut e, "d3"));
    assert!(near(d1[2], 100.0) && near(d2[2], 100.0) && near(d3[2], 100.0), "{d1:?} {d2:?} {d3:?}");
}

#[test]
fn light_dark_follows_color_scheme_and_preference() {
    let html = r#"<div id="n"></div><div id="d" style="color-scheme:dark"></div><div id="ld" style="color-scheme:light dark"><p id="kid"></p></div>"#;
    let css = "div, p { color: light-dark(rgb(1, 2, 3), rgb(200, 201, 202)); border: 1px solid light-dark(black, white) }";
    let mut e = engine(html, css, 400.0, 300.0);
    let v = |e: &Engine, id: &str, p: &str| e.computed_value(by_id(e, id), p);
    assert_eq!(v(&e, "n", "color"), "rgb(1, 2, 3)", "normal renders light");
    assert_eq!(v(&e, "d", "color"), "rgb(200, 201, 202)");
    assert_eq!(v(&e, "d", "border-top-color"), "rgb(255, 255, 255)");
    assert_eq!(v(&e, "ld", "color"), "rgb(1, 2, 3)", "light dark follows the light preference");
    e.set_dark(true);
    e.update(0.1);
    assert_eq!(v(&e, "ld", "color"), "rgb(200, 201, 202)", "and the dark one");
    assert_eq!(v(&e, "kid", "color"), "rgb(200, 201, 202)", "color-scheme inherits");
    assert_eq!(v(&e, "n", "color"), "rgb(1, 2, 3)", "normal stays light even when dark is preferred");
    assert_eq!(v(&e, "ld", "color-scheme"), "light dark");
}

#[test]
fn registered_custom_properties() {
    let css = r#"
        @property --size { syntax: "<length>"; inherits: true; initial-value: 10px }
        @property --local { syntax: "<color>"; inherits: false; initial-value: rgb(0, 0, 255) }
        @property --bad { syntax: "<length>"; inherits: false; initial-value: 7px }
        body { margin: 0 }
        #outer { font-size: 20px; --size: 2em; --local: red; --bad: red }
        #inner { font-size: 10px; height: var(--size); width: var(--bad); background-color: var(--local) }
        #lone { height: var(--size); width: 5px }
    "#;
    let mut e = engine(r#"<div id="outer"><div id="inner"></div></div><div id="lone"></div>"#, css, 400.0, 300.0);
    assert_eq!(e.computed_value(by_id(&e, "outer"), "--size"), "40px", "typed values compute where declared");
    let inner = rect(&mut e, "inner");
    assert!(near(inner[3], 40.0), "and inherit as the computed length, not as 2em of the child: {inner:?}");
    assert!(near(inner[2], 7.0), "an invalid value falls back to the initial value: {inner:?}");
    assert_eq!(e.computed_value(by_id(&e, "inner"), "background-color"), "rgb(0, 0, 255)", "non-inheriting resets to initial");
    assert!(near(rect(&mut e, "lone")[3], 10.0), "initial-value applies where nothing sets it");
}

#[test]
fn registered_custom_properties_animate() {
    let css = r#"
        @property --w { syntax: "<length>"; inherits: false; initial-value: 0px }
        @property --tint { syntax: "<color>"; inherits: false; initial-value: black }
        @property --plain { syntax: "*"; inherits: false }
        @keyframes grow { from { --w: 0px; --tint: rgb(0, 0, 0); --plain: 10px } to { --w: 100px; --tint: rgb(200, 100, 0); --plain: 90px } }
        body { margin: 0 }
        #a { height: 10px; width: var(--w); background-color: var(--tint); min-height: var(--plain, 0px); animation: grow 2s linear infinite }
    "#;
    let mut e = engine(r#"<div id="a"></div>"#, css, 800.0, 600.0);
    let a = by_id(&e, "a");
    e.update(10.0);
    e.update(10.5);
    let w: f32 = e.computed_value(a, "width").trim_end_matches("px").parse().unwrap();
    assert!((w - 25.0).abs() < 2.0, "a registered length interpolates: {w}");
    assert_eq!(e.computed_value(a, "background-color"), "rgb(50, 25, 0)");
    assert_eq!(e.computed_value(a, "min-height"), "10px", "an unregistered value flips at the midpoint");
    e.update(11.5);
    let w: f32 = e.computed_value(a, "width").trim_end_matches("px").parse().unwrap();
    assert!((w - 75.0).abs() < 2.0, "{w}");
    assert_eq!(e.computed_value(a, "min-height"), "90px");
}

#[test]
fn attr_works_in_any_property() {
    let html = r#"<div id="bar" data-pct="40" data-color="rgb(10, 20, 30)" style="height:10px"></div>
                  <div id="none" style="height:10px"></div>"#;
    let css = "body { margin: 0 } div { width: attr(data-pct %, 10%); background-color: attr(data-color type(<color>), red) }";
    let mut e = engine(html, css, 500.0, 300.0);
    assert!(near(rect(&mut e, "bar")[2], 200.0), "{:?}", rect(&mut e, "bar"));
    assert!(near(rect(&mut e, "none")[2], 50.0), "the fallback applies without the attribute");
    assert_eq!(e.computed_value(by_id(&e, "bar"), "background-color"), "rgb(10, 20, 30)");
    assert_eq!(e.computed_value(by_id(&e, "none"), "background-color"), "rgb(255, 0, 0)");
    let bar = by_id(&e, "bar");
    e.doc.set_attr(bar, "data-pct", "80");
    e.update(0.1);
    assert!(near(rect(&mut e, "bar")[2], 400.0), "attribute changes restyle: {:?}", rect(&mut e, "bar"));
}

#[test]
fn accent_color_and_dark_form_controls() {
    let html = r#"<input id="c" type="checkbox" checked><input id="t" type="text"><div style="color-scheme:dark"><input id="dt" type="text"><input id="dc" type="checkbox" checked style="accent-color:rgb(255, 200, 0)"></div>"#;
    let e = engine(html, "body { accent-color: rgb(200, 0, 100) }", 600.0, 300.0);
    let v = |id: &str, p: &str| e.computed_value(by_id(&e, id), p);
    assert_eq!(v("c", "background-color"), "rgb(200, 0, 100)", "AccentColor follows accent-color");
    assert_eq!(v("dc", "background-color"), "rgb(255, 200, 0)");
    assert_eq!(v("t", "background-color"), "rgb(255, 255, 255)");
    assert_eq!(v("dt", "background-color"), "rgb(59, 59, 59)", "dark controls under color-scheme: dark");
    assert_eq!(v("dt", "color"), "rgb(255, 255, 255)");
    let e = engine("<p>x</p>", ":root { color-scheme: dark }", 200.0, 100.0);
    assert_eq!(e.display_list().background, rendrix_css::Color::from_u8(18, 18, 18, 1.0), "a dark root darkens the canvas");
}

fn render_frame(e: &Engine) -> Option<Vec<u8>> {
    let ctx = rendrix_gfx::GpuContext::headless().ok()?;
    let mut r = rendrix_gfx::Renderer::new(ctx.device, ctx.queue, wgpu::TextureFormat::Rgba8Unorm);
    for up in e.take_image_uploads() {
        r.upload_image_as(up.id, &up.rgba, up.width, up.height);
    }
    let list = e.display_list().clone();
    let (w, h) = (list.width as u32, list.height as u32);
    let mut t = rendrix_gfx::TextSystem::new();
    Some(r.render_to_rgba(&list, &mut t, (w, h), 1.0))
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

fn close(a: [u8; 3], b: [u8; 3], tol: i32) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| (*x as i32 - *y as i32).abs() <= tol)
}

#[test]
fn mix_blend_mode_blends_with_the_backdrop() {
    let html = r#"<div style="position:absolute;left:0;top:0;width:100px;height:40px;background:rgb(200,100,50)"></div>
        <div style="position:absolute;left:0;top:0;width:50px;height:40px;background:rgb(128,128,128);mix-blend-mode:multiply"></div>
        <div style="position:absolute;left:50px;top:0;width:50px;height:40px;background:rgb(255,255,255);mix-blend-mode:difference"></div>
        <div style="position:absolute;left:0;top:50px;width:100px;height:40px;background:rgb(0,0,255);isolation:isolate"><div style="width:100px;height:40px;background:rgb(255,0,0);mix-blend-mode:screen"></div></div>"#;
    let mut e = engine(html, "body { margin: 0; background: white }", 120.0, 100.0);
    e.update(0.0);
    let Some(img) = render_frame(&e) else { return };
    assert!(close(px(&img, 120, 20, 20), [100, 50, 25], 2), "multiply: {:?}", px(&img, 120, 20, 20));
    assert!(close(px(&img, 120, 70, 20), [55, 155, 205], 2), "difference: {:?}", px(&img, 120, 70, 20));
    assert!(close(px(&img, 120, 50, 70), [255, 0, 255], 2), "screen inside an isolated group: {:?}", px(&img, 120, 50, 70));
    assert!(close(px(&img, 120, 110, 20), [255, 255, 255], 0), "outside");
}

#[test]
fn background_clip_text_paints_a_gradient_through_the_glyphs() {
    // Center the glyphs across the gradient midpoint regardless of platform font metrics.
    let html = r#"<div id="t" style="font: bold 60px sans-serif; line-height: 70px; text-align:center; width: 300px; background: linear-gradient(90deg, rgb(255,0,0), rgb(0,0,255)); background-clip: text; -webkit-background-clip: text; color: transparent">WWW</div>"#;
    let mut e = engine(html, "body { margin: 0; background: white }", 320.0, 80.0);
    e.update(0.0);
    let Some(img) = render_frame(&e) else { return };
    // Somewhere in the left glyphs there is red-ish ink and in the right ones blue-ish ink;
    // the gaps between glyphs and the box beyond the text stay white.
    let (mut reds, mut blues, mut ink) = (0, 0, 0);
    for y in 0..80u32 {
        for x in 0..320u32 {
            let p = px(&img, 320, x, y);
            if p != [255, 255, 255] {
                ink += 1;
                if p[0] > 150 && p[2] < 120 && x < 100 {
                    reds += 1;
                }
                if p[2] > 150 && p[0] < 150 && x > 120 {
                    blues += 1;
                }
            }
        }
    }
    assert!(reds > 50 && blues > 50, "gradient through the glyphs: reds {reds}, blues {blues}");
    assert!(ink < 320 * 70 / 2, "only the glyphs are painted, not the box: {ink}");
    assert_eq!(px(&img, 320, 310, 40), [255, 255, 255]);
}

#[test]
fn background_clip_boxes_and_blend_modes_parse() {
    let html = r#"<div id="a" style="width:40px;height:40px;padding:10px;border:5px solid black;background:red content-box;"></div>"#;
    let e = engine(html, "body { margin: 0; background: white }", 120.0, 100.0);
    let s = e.style_of(by_id(&e, "a")).unwrap();
    assert_eq!(s.background_clip, vec![rendrix_css::BackgroundClip::ContentBox]);
    let Some(img) = render_frame(&e) else { return };
    assert_eq!(px(&img, 120, 10, 10), [255, 255, 255], "padding area left unpainted");
    assert_eq!(px(&img, 120, 30, 30), [255, 0, 0], "content box painted");
}

fn ink(img: &[u8], w: u32, h: u32, pred: impl Fn([u8; 3]) -> bool) -> usize {
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| pred(px(img, w, x, y))).count()
}

#[test]
fn text_stroke_outlines_glyphs() {
    let page = |extra: &str| format!(r#"<div style="font: bold 80px sans-serif; line-height: 90px; {extra}">HI</div>"#);
    let css = "body { margin: 0; background: white }";
    let mut filled = engine(&page("color: black"), css, 200.0, 100.0);
    filled.update(0.0);
    let Some(a) = render_frame(&filled) else { return };
    let mut hollow = engine(&page("color: transparent; -webkit-text-stroke: 3px rgb(255, 0, 0)"), css, 200.0, 100.0);
    hollow.update(0.0);
    let b = render_frame(&hollow).unwrap();
    let solid = ink(&a, 200, 100, |p| p[0] < 128);
    let red = ink(&b, 200, 100, |p| p[0] > 200 && p[1] < 100);
    let dark = ink(&b, 200, 100, |p| p[0] < 128);
    assert!(red > 200, "the outline is drawn in the stroke colour: {red}");
    assert!(red < solid, "hollow: the glyph interiors are erased ({red} red vs {solid} solid)");
    assert_eq!(dark, 0, "no fill");
    let mut both = engine(&page("color: black; -webkit-text-stroke: 2px rgb(255, 0, 0)"), css, 200.0, 100.0);
    both.update(0.0);
    let c = render_frame(&both).unwrap();
    assert!(ink(&c, 200, 100, |p| p[0] < 60 && p[1] < 60) > solid / 2, "an opaque fill stays on top of the stroke");
}

#[test]
fn text_decoration_longhands() {
    let html = r#"<div id="u" style="font: 20px sans-serif; line-height: 30px; text-decoration: underline wavy rgb(255, 0, 0) 3px; text-underline-offset: 6px">Hello world</div>
                  <div id="v" style="font: 20px sans-serif; line-height: 30px; text-decoration-line: line-through; text-decoration-color: rgb(0, 0, 255); text-decoration-thickness: 10%; text-decoration-style: double">Hello</div>"#;
    let mut e = engine(html, "body { margin: 0; background: white }", 200.0, 70.0);
    let s = e.style_of(by_id(&e, "u")).unwrap();
    assert!(s.text_decoration.underline);
    assert_eq!(s.text_decoration.style, rendrix_css::DecorationStyle::Wavy);
    assert_eq!(s.text_decoration.color, Some(rendrix_css::Color::from_u8(255, 0, 0, 1.0)));
    assert_eq!(s.text_decoration.thickness, Some(rendrix_css::Dim::Px(3.0)));
    assert_eq!(s.text_underline_offset, Some(rendrix_css::Dim::Px(6.0)));
    let v = e.style_of(by_id(&e, "v")).unwrap();
    assert!(v.text_decoration.line_through && v.text_decoration.style == rendrix_css::DecorationStyle::Double);
    e.update(0.0);
    let Some(img) = render_frame(&e) else { return };
    assert!(ink(&img, 200, 70, |p| p[0] > 200 && p[1] < 80 && p[2] < 80) > 50, "a red wavy underline");
    assert!(ink(&img, 200, 70, |p| p[2] > 200 && p[0] < 80) > 20, "a blue double line-through");
}

#[test]
fn vertical_align_in_cells_and_lines() {
    let html = r#"<table style="border-spacing:0"><tr><td id="tall" style="height:100px;padding:0">x</td>
        <td id="mid" style="vertical-align:middle;padding:0"><span id="m">mid</span></td>
        <td id="bot" style="vertical-align:bottom;padding:0"><span id="b">bot</span></td>
        <td id="top" style="vertical-align:top;padding:0"><span id="t">top</span></td></tr></table>
        <div style="line-height:20px"><img id="i1" style="display:inline-block;width:10px;height:10px;vertical-align:top"><span style="display:inline-block;width:10px;height:60px"></span><img id="i2" style="display:inline-block;width:10px;height:10px;vertical-align:bottom"></div>"#;
    let mut e = engine(html, "body { margin: 0; font: 16px sans-serif }", 400.0, 300.0);
    let (mid, m) = (rect(&mut e, "mid"), rect(&mut e, "m"));
    assert!(near(mid[3], 100.0), "the cell fills the row: {mid:?}");
    assert!(near(m[1] + m[3] / 2.0, mid[1] + 50.0), "middle: {m:?} in {mid:?}");
    let (bot, b) = (rect(&mut e, "bot"), rect(&mut e, "b"));
    assert!(near(b[1] + b[3], bot[1] + bot[3]), "bottom: {b:?} in {bot:?}");
    let (top, t) = (rect(&mut e, "top"), rect(&mut e, "t"));
    assert!(near(t[1], top[1]), "top: {t:?} in {top:?}");
    let (i1, i2) = (rect(&mut e, "i1"), rect(&mut e, "i2"));
    assert!(i2[1] - i1[1] > 40.0, "top and bottom inline boxes sit at opposite ends of the line: {i1:?} {i2:?}");
}

#[test]
fn small_property_gaps_parse() {
    let html = r#"<div id="a" style="outline: 2px dashed red; font-variant-numeric: tabular-nums slashed-zero; font-feature-settings: 'ss01', 'liga' off; overflow-wrap: anywhere; hyphens: none; border: 3px inset gray"></div>
                  <div id="b" style="outline: 2px red; word-wrap: break-word; font-variant: small-caps; font-kerning: none"></div>"#;
    let e = engine(html, "body { margin: 0 }", 400.0, 300.0);
    let a = e.style_of(by_id(&e, "a")).unwrap();
    assert_eq!(a.outline_style, rendrix_css::BorderStyle::Dashed);
    assert_eq!(a.font_features.numeric, vec![(*b"tnum", 1), (*b"zero", 1)]);
    assert_eq!(a.font_features.settings, vec![(*b"ss01", 1), (*b"liga", 0)]);
    assert_eq!(a.overflow_wrap, rendrix_css::OverflowWrap::Anywhere);
    assert_eq!(a.hyphens, rendrix_css::Hyphens::None);
    assert_eq!(a.border_style[0], rendrix_css::BorderStyle::Inset);
    let b = e.style_of(by_id(&e, "b")).unwrap();
    assert_eq!(b.outline_style, rendrix_css::BorderStyle::None, "no style keyword: no outline");
    assert_eq!(b.overflow_wrap, rendrix_css::OverflowWrap::BreakWord);
    assert_eq!(b.font_features.caps, vec![(*b"smcp", 1)]);
    assert_eq!(b.font_features.kerning, vec![(*b"kern", 0)]);
    assert_eq!(e.computed_value(by_id(&e, "a"), "outline-style"), "dashed");
}

#[test]
fn list_markers_types_and_positions() {
    let html = r#"<ol id="o" style="list-style-type: upper-roman"><li id="a">x</li><li>y</li><li id="c">z</li></ol>
                  <ul style="list-style: square inside"><li id="i">x</li></ul>
                  <ol start="3" reversed style="list-style-type: lower-alpha"><li id="r">a</li></ol>"#;
    let e = engine(html, "body { margin: 0 }", 400.0, 300.0);
    let a = e.style_of(by_id(&e, "a")).unwrap();
    assert_eq!(a.list_style_type, rendrix_css::ListStyleType::UpperRoman, "inherited from the list");
    assert_eq!(a.list_style_type.marker(4).as_deref(), Some("IV. "));
    assert_eq!(rendrix_css::ListStyleType::LowerAlpha.marker(28).as_deref(), Some("ab. "));
    assert_eq!(rendrix_css::ListStyleType::parse("'→ '"), Some(rendrix_css::ListStyleType::String("→ ".into())));
    let i = e.style_of(by_id(&e, "i")).unwrap();
    assert_eq!(i.list_style_type, rendrix_css::ListStyleType::Square);
    assert_eq!(i.list_style_position, rendrix_css::ListStylePosition::Inside);
    assert!(e.style_of(by_id(&e, "r")).unwrap().list_style_type == rendrix_css::ListStyleType::LowerAlpha);
}

#[test]
fn outside_markers_hang_in_the_gutter() {
    let html = r#"<ul style="margin:0;padding-left:40px;font:20px sans-serif;line-height:24px"><li>xx</li></ul>
                  <ul style="margin:0;padding-left:40px;font:20px sans-serif;line-height:24px;list-style-position:inside"><li>xx</li></ul>"#;
    let e = engine(html, "body { margin: 0; background: white } li { color: black }", 200.0, 60.0);
    let Some(img) = render_frame(&e) else { return };
    let ink_in = |x0: u32, x1: u32, y0: u32, y1: u32| (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| px(&img, 200, x, y)[0] < 128).count();
    assert!(ink_in(0, 40, 0, 24) > 4, "outside marker sits left of the content box");
    assert_eq!(ink_in(0, 40, 24, 48), 0, "inside marker is in the content box");
    assert!(ink_in(40, 60, 24, 48) > 4, "inside marker starts the line");
}

#[test]
fn smooth_scroll_eases_to_the_target() {
    let html = r#"<div id="s" style="height:100px;overflow:auto;scroll-behavior:smooth"><div style="height:1000px"></div></div>"#;
    let mut e = engine(html, "body { margin: 0 }", 200.0, 200.0);
    let s = by_id(&e, "s");
    assert!(e.prefers_smooth_scroll(s));
    e.smooth_scroll_to(s, 0.0, 300.0);
    assert_eq!(e.scroll_target(s), (0.0, 300.0));
    let mid = e.update(0.15);
    assert!(mid.animating, "still scrolling");
    let y = e.get_scroll(s).1;
    assert!(y > 50.0 && y < 250.0, "half way: {y}");
    e.update(0.5);
    assert_eq!(e.get_scroll(s).1, 300.0);
    // An instant scroll cancels a running smooth one.
    e.smooth_scroll_to(s, 0.0, 0.0);
    e.set_scroll(s, 0.0, 120.0);
    e.update(1.0);
    assert_eq!(e.get_scroll(s).1, 120.0);
}

#[test]
fn appearance_scrollbars_and_attachment() {
    let html = r#"<input id="c" type="checkbox" checked style="appearance:none;-webkit-appearance:none;width:30px;height:30px;margin:0;border:0;background:white">
                  <div id="s" style="height:50px;overflow:auto;scrollbar-width:thin;scrollbar-color:red blue"><div style="height:500px"></div></div>
                  <div id="b" style="background: url(a.png) fixed, linear-gradient(red, blue)"></div>
                  <div id="h" style="will-change: transform; contain: layout paint; content-visibility: auto; transition-behavior: allow-discrete"></div>"#;
    let e = engine(html, "body { margin: 0; background: white }", 200.0, 200.0);
    let s = e.style_of(by_id(&e, "s")).unwrap();
    assert_eq!(s.scrollbar_width, rendrix_css::ScrollbarWidth::Thin);
    assert_eq!(s.scrollbar_color, Some((rendrix_css::Color::from_u8(255, 0, 0, 1.0), rendrix_css::Color::from_u8(0, 0, 255, 1.0))));
    let b = e.style_of(by_id(&e, "b")).unwrap();
    assert_eq!(b.background_attachment, vec![rendrix_css::BackgroundAttachment::Fixed, rendrix_css::BackgroundAttachment::Scroll]);
    assert_eq!(e.style_of(by_id(&e, "c")).unwrap().appearance, rendrix_css::Appearance::None);
    let Some(img) = render_frame(&e) else { return };
    assert_eq!(px(&img, 200, 15, 15), [255, 255, 255], "appearance:none draws no check mark");
}

#[test]
fn fit_content_function_caps_shrink_to_fit() {
    let html = r#"<div style="width:600px">
        <div id="a" style="width:fit-content(150px);font:20px sans-serif">some words that run on well past the cap</div>
        <div id="b" style="width:fit-content(400px);font:20px sans-serif">short</div>
        <div id="c" style="width:fit-content(50%);font:20px sans-serif">some words that run on well past the cap</div>
    </div>"#;
    let mut e = engine(html, "body { margin: 0 }", 800.0, 600.0);
    let a = rect(&mut e, "a");
    assert!(near(a[2], 150.0), "capped at L: {a:?}");
    let b = rect(&mut e, "b");
    assert!(b[2] < 100.0, "shrinks to max-content under L: {b:?}");
    let c = rect(&mut e, "c");
    assert!(near(c[2], 300.0), "percent of the available width: {c:?}");
}

#[test]
fn image_set_and_cross_fade_pick_an_image() {
    let html = r#"<div id="a" style="background-image: image-set('a@2x.png' 2x, url(a.png) 1x)"></div>
                  <div id="b" style="background-image: -webkit-image-set(url(x.avif) type('image/avif') 1x, url(x.png) type('image/png') 1x)"></div>
                  <div id="c" style="background-image: cross-fade(url(p.png) 30%, url(q.png) 70%)"></div>"#;
    let e = engine(html, "", 200.0, 200.0);
    let url = |id: &str| match &e.style_of(by_id(&e, id)).unwrap().background_images[..] {
        [rendrix_css::BackgroundImage::Url(u)] => u.clone(),
        other => panic!("{id}: {other:?}"),
    };
    assert_eq!(url("a"), "a.png");
    assert_eq!(url("b"), "x.png");
    assert_eq!(url("c"), "q.png");
}

#[test]
fn border_image_nine_slices_and_gradients() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="30"><rect width="30" height="30" fill="#ff0000"/><rect x="10" y="10" width="10" height="10" fill="#0000ff"/></svg>"##;
    let mut assets = MapAssets::default();
    assets.0.insert("b.svg".into(), svg.as_bytes().to_vec());
    let html = r#"<div id="a" style="position:absolute;left:0;top:0;width:60px;height:60px;border:10px solid black;border-image:url(b.svg) 10 fill"></div>
        <div id="g" style="position:absolute;left:100px;top:0;width:60px;height:60px;border:10px solid black;border-image:linear-gradient(90deg, rgb(255,0,0), rgb(0,0,255)) 1"></div>
        <div id="p" style="border-image-source:url(x.png);border-image-slice:30% fill;border-image-width:2 auto;border-image-outset:4px;border-image-repeat:round space"></div>"#;
    let src = format!("<html><head><style>body {{ margin: 0; background: white }}</style></head><body>{html}</body></html>");
    let mut e = Engine::with_document(Document::parse(&src), Box::new(assets));
    e.set_viewport(200.0, 100.0, 1.0);
    e.update(0.0);
    let p = e.style_of(by_id(&e, "p")).unwrap();
    let bi = &p.border_image;
    assert!(bi.fill);
    assert_eq!(bi.slice[0], rendrix_css::BorderImageValue::Dim(rendrix_css::Dim::Percent(30.0)));
    assert_eq!(bi.width[1], rendrix_css::BorderImageValue::Auto);
    assert_eq!(bi.repeat, [rendrix_css::BorderImageRepeat::Round, rendrix_css::BorderImageRepeat::Space]);
    let Some(img) = render_frame(&e) else { return };
    assert!(close(px(&img, 200, 5, 40), [255, 0, 0], 8), "left edge from the image: {:?}", px(&img, 200, 5, 40));
    assert!(close(px(&img, 200, 40, 40), [0, 0, 255], 8), "middle slice with fill: {:?}", px(&img, 200, 40, 40));
    let l = px(&img, 200, 104, 40);
    let r = px(&img, 200, 175, 40);
    assert!(l[0] > 200 && l[2] < 60 && r[2] > 200 && r[0] < 60, "gradient border: {l:?} {r:?}");
    assert_eq!(px(&img, 200, 140, 40), [255, 255, 255], "no fill: the middle stays clear");
}

fn texts(e: &Engine) -> Vec<String> {
    e.display_list()
        .items
        .iter()
        .filter_map(|i| if let rendrix_gfx::Item::Text(t) = i { Some(t.content.runs.iter().map(|r| r.text.clone()).collect::<String>()) } else { None })
        .collect()
}

#[test]
fn counters_and_content_lists() {
    let html = r#"<article><h2>A</h2><h3>x</h3><h3>y</h3><h2>B</h2><h3>z</h3></article>
                  <p id="q" data-who="Ada">hi</p><ol class="n"><li>a<ol class="n"><li>b</li><li>c</li></ol></li></ol>"#;
    let css = r#"body { margin: 0 } article { counter-reset: sec }
        h2 { counter-increment: sec; counter-reset: sub } h2::before { content: counter(sec, upper-roman) ". " }
        h3::before { counter-increment: sub; content: counter(sec) "." counter(sub, lower-alpha) " " }
        #q::before { content: open-quote attr(data-who) ": " } #q::after { content: close-quote "\2192" }
        ol.n { counter-reset: item; list-style: none } ol.n > li::before { counter-increment: item; content: counters(item, ".") " " }"#;
    let e = engine(html, css, 600.0, 600.0);
    let t = texts(&e);
    for want in ["I. A", "1.a x", "1.b y", "II. B", "2.a z", "\u{201C}Ada: hi\u{201D}\u{2192}", "1 a", "1.1 b", "1.2 c"] {
        assert!(t.iter().any(|s| s == want), "missing {want:?} in {t:?}");
    }
}

#[test]
fn text_indent_object_position_logical_borders_and_individual_transforms() {
    let html = r#"<p id="p" style="margin:0;width:300px;font:20px sans-serif;line-height:24px;text-indent:60px;color:black">xx</p>
        <div id="b" style="border-inline:3px solid red;border-block-start-width:7px;border-block-start-style:solid;border-start-end-radius:9px"></div>
        <div id="t" style="width:20px;height:20px;translate:10px 5px;rotate:90deg;scale:200%"></div>"#;
    let e = engine(html, "body { margin: 0; background: white }", 400.0, 200.0);
    let b = e.style_of(by_id(&e, "b")).unwrap();
    assert_eq!(b.border_width[1], 3.0);
    assert_eq!(b.border_width[3], 3.0);
    assert_eq!(b.border_width[0], 7.0);
    assert_eq!(b.border_color[3], rendrix_css::Color::from_u8(255, 0, 0, 1.0));
    let t = e.style_of(by_id(&e, "t")).unwrap();
    assert_eq!(t.full_transform().len(), 3);
    assert_eq!(t.scale, vec![rendrix_css::TransformOp::Scale(2.0, 2.0)]);
    let Some(img) = render_frame(&e) else { return };
    let ink = |x0: u32, x1: u32| (0..24u32).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| px(&img, 400, x, y)[0] < 100).count();
    assert_eq!(ink(0, 58), 0, "the first line starts after the indent");
    assert!(ink(60, 90) > 4, "text after the indent");
}

#[test]
fn object_position_places_the_picture() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#ff0000"/></svg>"##;
    let mut assets = MapAssets::default();
    assets.0.insert("r.svg".into(), svg.as_bytes().to_vec());
    let html = r#"<img src="r.svg" style="position:absolute;left:0;top:0;width:100px;height:40px;object-fit:none;object-position:right 0 top 0">
                  <img src="r.svg" style="position:absolute;left:0;top:50px;width:100px;height:40px;object-fit:contain;object-position:0 50%">"#;
    let src = format!("<html><head><style>body {{ margin: 0; background: white }}</style></head><body>{html}</body></html>");
    let mut e = Engine::with_document(Document::parse(&src), Box::new(assets));
    e.set_viewport(120.0, 100.0, 1.0);
    e.update(0.0);
    let Some(img) = render_frame(&e) else { return };
    assert!(close(px(&img, 120, 90, 5), [255, 0, 0], 8), "none + right top: {:?}", px(&img, 120, 90, 5));
    assert_eq!(px(&img, 120, 10, 5), [255, 255, 255]);
    assert!(close(px(&img, 120, 20, 70), [255, 0, 0], 8), "contain + left: {:?}", px(&img, 120, 20, 70));
    assert_eq!(px(&img, 120, 60, 70), [255, 255, 255]);
}

#[test]
fn transforms_3d_parse_and_flatten() {
    let html = r#"<div id="a" style="width:100px;height:50px;transform:rotateY(60deg)"></div>
                  <div id="b" style="width:100px;height:50px;transform:matrix3d(1,0,0,0, 0,1,0,0, 0,0,1,0, 10,20,0,1)"></div>
                  <div id="c" style="perspective:500px;perspective-origin:left top;transform-style:preserve-3d;backface-visibility:hidden"></div>
                  <div id="d" style="translate:1px 2px 3px;rotate:y 30deg;scale:1 2 3"></div>"#;
    let mut e = engine(html, "body { margin: 0 }", 400.0, 300.0);
    let st = |e: &Engine, id: &str| e.style_of(by_id(e, id)).unwrap();
    let a = st(&e, "a");
    assert!(a.transform.iter().any(|o| o.is_3d()), "{:?}", a.transform);
    let c = st(&e, "c");
    assert_eq!(c.perspective, Some(500.0));
    assert_eq!(c.transform_style, rendrix_css::TransformStyle::Preserve3d);
    assert_eq!(c.backface_visibility, rendrix_css::BackfaceVisibility::Hidden);
    let d = st(&e, "d");
    assert!(d.translate.iter().chain(&d.rotate).chain(&d.scale).all(|o| o.is_3d()), "{:?} {:?} {:?}", d.translate, d.rotate, d.scale);
    // Bounds use the orthographic flattening: rotateY(60deg) halves the width about the centre.
    let r = rect(&mut e, "a");
    assert!(near(r[0], 25.0) && near(r[2], 50.0), "{r:?}");
    let b = rect(&mut e, "b");
    assert!(b[2] > 0.0);
}

#[test]
fn perspective_projects_a_rotated_card() {
    // A card turned about its vertical axis under perspective: the near edge is taller.
    let html = r#"<div style="perspective:300px;width:200px;height:200px;margin:50px">
                    <div id="card" style="width:200px;height:200px;background:#ff0000;transform:rotateY(45deg)"></div>
                  </div>"#;
    let e = engine(html, "body { margin: 0; background: #ffffff }", 300.0, 300.0);
    let Some(img) = render_frame(&e) else { return };
    let red = |c: [u8; 3]| c[0] > 200 && c[1] < 80 && c[2] < 80;
    let col = |x: u32| (0..300).filter(|&y| red(px(&img, 300, x, y))).count();
    // rotateY(45deg) swings the left edge toward the viewer: the card spans about x 58..207,
    // taller than 200px near its left edge and shorter near its right: a trapezoid.
    let (l, r) = (col(70), col(200));
    assert!(l > 215 && (140..190).contains(&r), "left {l} right {r}");
    assert!(!red(px(&img, 300, 230, 150)) && red(px(&img, 300, 62, 150)));
}

#[test]
fn backface_hidden_skips_the_flipped_face() {
    let html = r#"<div style="perspective:600px;width:100px;height:100px">
                    <div id="flip" style="transform-style:preserve-3d;width:100px;height:100px;position:relative;transform:rotateY(180deg)">
                      <div style="position:absolute;inset:0;background:#ff0000;backface-visibility:hidden"></div>
                      <div style="position:absolute;inset:0;background:#0000ff;backface-visibility:hidden;transform:rotateY(180deg)"></div>
                    </div>
                  </div>"#;
    let e = engine(html, "body { margin: 0; background: #ffffff }", 100.0, 100.0);
    let Some(img) = render_frame(&e) else { return };
    let c = px(&img, 100, 50, 50);
    assert!(close(c, [0, 0, 255], 40), "{c:?}");
}

#[test]
fn anchor_functions_place_and_size_boxes() {
    let html = r#"<div style="position:relative;width:600px;height:400px">
                    <div id="btn" style="position:absolute;left:100px;top:50px;width:80px;height:30px;anchor-name:--btn"></div>
                    <div id="tip" style="position:absolute;position-anchor:--btn;top:calc(anchor(bottom) + 8px);left:anchor(left);width:anchor-size(width);height:20px"></div>
                    <div id="side" style="position:absolute;left:anchor(--btn right);bottom:anchor(--btn top);width:10px;height:10px"></div>
                    <div id="lost" style="position:absolute;top:anchor(--nope bottom, 7px);left:3px;width:10px;height:10px"></div>
                  </div>"#;
    let mut e = engine(html, "body { margin: 0 }", 800.0, 600.0);
    let tip = rect(&mut e, "tip");
    assert!(near(tip[0], 100.0) && near(tip[1], 88.0) && near(tip[2], 80.0), "{tip:?}");
    let side = rect(&mut e, "side");
    assert!(near(side[0], 180.0) && near(side[1], 40.0), "{side:?}");
    let lost = rect(&mut e, "lost");
    assert!(near(lost[0], 3.0) && near(lost[1], 7.0), "fallback is used when the anchor is missing: {lost:?}");
    // Moving the anchor moves what is tethered to it on the next (incremental) layout.
    let btn = by_id(&e, "btn");
    e.doc.set_attr(btn, "style", "position:absolute;left:300px;top:10px;width:120px;height:30px;anchor-name:--btn");
    e.update(0.016);
    let tip = rect(&mut e, "tip");
    assert!(near(tip[0], 300.0) && near(tip[1], 48.0) && near(tip[2], 120.0), "{tip:?}");
}

#[test]
fn position_area_and_try_fallbacks() {
    let html = r#"<div id="a" style="position:absolute;left:200px;top:100px;width:100px;height:40px;anchor-name:--a"></div>
                  <div id="below" style="position:absolute;position-anchor:--a;position-area:bottom;width:60px;height:20px"></div>
                  <div id="corner" style="position:absolute;position-anchor:--a;position-area:top right;width:30px;height:30px"></div>
                  <div id="spans" style="position:absolute;position-anchor:--a;position-area:bottom span-right;width:30px;height:10px;margin-top:4px"></div>
                  <div id="z" style="position:absolute;left:300px;top:560px;width:50px;height:20px;anchor-name:--z"></div>
                  <div id="flip" style="position:absolute;position-anchor:--z;position-area:bottom;position-try-fallbacks:flip-block;width:40px;height:60px"></div>"#;
    let mut e = engine(html, "body { margin: 0 }", 800.0, 600.0);
    let below = rect(&mut e, "below");
    assert!(near(below[0], 220.0) && near(below[1], 140.0), "{below:?}");
    let corner = rect(&mut e, "corner");
    assert!(near(corner[0], 300.0) && near(corner[1], 70.0), "{corner:?}");
    let spans = rect(&mut e, "spans");
    assert!(near(spans[0], 200.0) && near(spans[1], 144.0), "{spans:?}");
    // Below `--z` would overflow the 600px viewport, so it flips above.
    let flip = rect(&mut e, "flip");
    assert!(near(flip[0], 305.0) && near(flip[1], 500.0), "{flip:?}");
}

#[test]
fn scroll_and_view_timelines_drive_animations() {
    let html = r#"<div id="sc" style="height:100px;overflow:auto;width:200px">
                    <div id="bar" style="height:10px;animation:grow linear both;animation-timeline:scroll()"></div>
                    <div style="height:290px"></div>
                    <div id="card" style="height:50px;animation:fade linear both;animation-timeline:view();animation-range:entry"></div>
                    <div style="height:200px"></div>
                  </div>"#;
    let css = "body { margin: 0 } @keyframes grow { from { opacity: 0 } to { opacity: 1 } } @keyframes fade { from { opacity: 0.2 } to { opacity: 1 } }";
    let mut e = engine(html, css, 400.0, 300.0);
    let sc = by_id(&e, "sc");
    let op = |e: &Engine, id: &str| e.computed_value(by_id(e, id), "opacity").parse::<f32>().unwrap();
    assert!(op(&e, "bar") < 0.01, "{}", op(&e, "bar"));
    // Content is 550px tall in a 100px view: 450px of scroll.
    e.set_scroll(sc, 0.0, 225.0);
    e.update(0.1);
    e.update(0.11);
    assert!((op(&e, "bar") - 0.5).abs() < 0.03, "{}", op(&e, "bar"));
    // The card starts 300px down: its entry range is scroll 200..250. Halfway through it at 225.
    assert!((op(&e, "card") - 0.6).abs() < 0.05, "{}", op(&e, "card"));
    e.set_scroll(sc, 0.0, 450.0);
    e.update(0.2);
    e.update(0.21);
    assert!(op(&e, "bar") > 0.97, "{}", op(&e, "bar"));
    assert!(op(&e, "card") > 0.97, "{}", op(&e, "card"));
}

#[test]
fn scroll_snap_settles_on_the_nearest_item() {
    let html = r#"<div id="sc" style="height:100px;overflow:auto;width:200px;scroll-snap-type:y mandatory;scroll-padding-top:10px">
                    <div style="height:100px;scroll-snap-align:start"></div>
                    <div style="height:100px;scroll-snap-align:start;scroll-margin-top:5px"></div>
                    <div style="height:100px;scroll-snap-align:start"></div>
                    <div style="height:100px;scroll-snap-align:start"></div>
                  </div>"#;
    let mut e = engine(html, "body { margin: 0 }", 400.0, 300.0);
    let sc = by_id(&e, "sc");
    assert!(e.scroll_by(50.0, 50.0, 0.0, 70.0));
    e.update(0.05);
    // Still scrolling: no snap yet.
    assert!(near(e.get_scroll(sc).1, 70.0), "{:?}", e.get_scroll(sc));
    e.update(0.3);
    e.update(0.7);
    // Item 2 starts at 100; minus its 5px margin and the 10px padding.
    assert!(near(e.get_scroll(sc).1, 85.0), "{:?}", e.get_scroll(sc));
    let s = e.style_of(sc).unwrap();
    assert_eq!(s.scroll_snap_type, Some((2, true)));
}

#[test]
fn view_transitions_crossfade_and_morph_named_elements() {
    let html = r#"<div id="box" style="position:absolute;left:0;top:0;width:40px;height:40px;background:#ff0000;view-transition-name:hero"></div>"#;
    let mut e = engine(html, "body { margin: 0; background: #ffffff }", 300.0, 100.0);
    let id = e.capture_view_transition();
    let b = by_id(&e, "box");
    e.doc.set_attr(b, "style", "position:absolute;left:200px;top:0;width:40px;height:40px;background:#ff0000;view-transition-name:hero");
    let body = e.doc.body().unwrap();
    e.doc.set_attr(body, "style", "background:#000000");
    // While the update runs the old frame stays on screen.
    e.update(1.0);
    let Some(img) = render_frame(&e) else { return };
    assert!(close(px(&img, 300, 20, 20), [255, 0, 0], 30) && close(px(&img, 300, 150, 60), [255, 255, 255], 30));
    assert!(e.start_view_transition(id) > 0.0);
    // Halfway: the box is halfway along and the page halfway between white and black.
    e.update(1.125);
    let img = render_frame(&e).unwrap();
    let mid = px(&img, 300, 120, 20);
    assert!(mid[0] > 200 && mid[1] < 90, "box in transit: {mid:?}");
    assert!(!close(px(&img, 300, 20, 20), [255, 0, 0], 60) && !close(px(&img, 300, 220, 20), [255, 0, 0], 60));
    let bg = px(&img, 300, 150, 80);
    assert!((60..200).contains(&bg[0]), "crossfading background: {bg:?}");
    // Done: the new frame alone.
    e.update(1.4);
    e.update(1.41);
    let img = render_frame(&e).unwrap();
    assert!(close(px(&img, 300, 220, 20), [255, 0, 0], 30) && close(px(&img, 300, 150, 80), [0, 0, 0], 30));
}

#[test]
fn gradient_masks_fade_and_tile() {
    let html = r#"<div style="width:200px;height:40px;background:#ff0000;mask-image:linear-gradient(to right, black, transparent)"></div>
                  <div style="width:200px;height:40px;background:#0000ff;-webkit-mask:linear-gradient(black, black) 50% 0 / 100px 100% no-repeat"></div>"#;
    let e = engine(html, "body { margin: 0; background: #ffffff }", 200.0, 80.0);
    let Some(img) = render_frame(&e) else { return };
    // Fades from solid red at the left to the white page at the right.
    let (l, m, r) = (px(&img, 200, 2, 20), px(&img, 200, 100, 20), px(&img, 200, 197, 20));
    assert!(close(l, [255, 0, 0], 20) && close(r, [255, 255, 255], 25), "{l:?} {r:?}");
    assert!((90..170).contains(&m[1]) && m[0] > 230, "half faded {m:?}");
    // A centred 100px no-repeat tile: blue in the middle, nothing at the sides.
    assert!(close(px(&img, 200, 100, 60), [0, 0, 255], 10));
    assert!(close(px(&img, 200, 20, 60), [255, 255, 255], 10) && close(px(&img, 200, 180, 60), [255, 255, 255], 10));
}

#[test]
fn height_transitions() {
    let mut e = engine(
        r#"<div id="panel"><div style="height:100px"></div></div><div id="after"></div>"#,
        "body{margin:0} #panel{height:0;overflow:hidden;padding:7px 0 13px;border:2px solid;transition:height 1s linear}
         #panel.open{height:auto} #after{height:10px}",
        400.0, 400.0,
    );
    let panel = by_id(&e, "panel");
    let after = by_id(&e, "after");
    for (start, open, initial, end) in [(1.0, true, 24.0, 124.0), (3.0, false, 124.0, 24.0)] {
        e.doc.toggle_class(panel, "open", Some(open));
        e.update(start);
        assert!(near(e.element_rect(panel).unwrap()[3], initial));
        e.update(start + 0.5);
        let mid = e.element_rect(panel).unwrap()[3];
        assert!(near(mid, 74.0), "open={open}, midpoint={mid}");
        let info = e.update(start + 1.0);
        assert!(info.repainted && !info.animating);
        // Inspect this very frame, without ensure_layout or another update.
        assert!(near(e.element_rect(panel).unwrap()[3], end));
        assert!(near(e.element_rect(after).unwrap()[1], end));
    }
}

#[test]
fn keyframe_final_frame_updates_layout_with_and_without_fill() {
    let mut e = engine(
        r#"<div id="reset"></div><div id="keep"></div>"#,
        "@keyframes grow {from{height:20px}to{height:100px}}
         div{height:10px;animation:grow 1s linear} #keep{animation-fill-mode:forwards}",
        400.0, 400.0,
    );
    e.update(0.5);
    for id in ["reset", "keep"] {
        assert!(near(e.element_rect(by_id(&e, id)).unwrap()[3], 60.0));
    }
    e.update(1.0);
    assert!(near(e.element_rect(by_id(&e, "reset")).unwrap()[3], 10.0));
    assert!(near(e.element_rect(by_id(&e, "keep")).unwrap()[3], 100.0));
}

#[test]
fn shadows_fade_between_none_and_multiple_layers() {
    let mut e = engine(
        r#"<div id="card">Title</div>"#,
        "div{transition:box-shadow 1s linear,text-shadow 1s linear}
         .lift{box-shadow:0 8px 20px 4px red,inset 0 0 6px blue;text-shadow:2px 4px 8px red}",
        400.0, 400.0,
    );
    let card = by_id(&e, "card");
    for (start, on) in [(1.0, true), (3.0, false)] {
        e.doc.toggle_class(card, "lift", Some(on));
        e.update(start);
        e.update(start + 0.5);
        let s = e.style_of(card).unwrap();
        assert_eq!(s.box_shadow.len(), 2);
        assert_eq!(s.box_shadow[0].dy, 4.0);
        assert_eq!(s.box_shadow[0].spread, 2.0);
        assert!(s.box_shadow[1].inset);
        assert_eq!(s.box_shadow[1].color.a, 0.5);
        assert_eq!(s.text_shadow[0].dx, 1.0);
        assert_eq!(s.text_shadow[0].color.a, 0.5);
        e.update(start + 1.0);
    }
}

#[test]
fn filter_transitions_and_backdrop_keyframes() {
    use rendrix_css::FilterOp::*;
    let mut e = engine(
        r#"<div id="glass"></div>"#,
        "@keyframes frost{from{backdrop-filter:none}to{backdrop-filter:blur(16px) saturate(2)}}
         div{transition:filter 1s linear;animation:frost 1s linear}
         .active{filter:brightness(1.5) grayscale(1) drop-shadow(4px 8px 6px red)}",
        400.0, 400.0,
    );
    let glass = by_id(&e, "glass");
    e.doc.toggle_class(glass, "active", Some(true));
    e.update(0.0);
    e.update(0.5);
    let s = e.style_of(glass).unwrap();
    assert_eq!(s.backdrop_filter, [Blur(8.0), Saturate(1.5)]);
    assert_eq!(s.filter[..2], [Brightness(1.25), Grayscale(0.5)]);
    let DropShadow { dx, dy, color, .. } = s.filter[2] else { panic!("missing drop-shadow") };
    assert_eq!((dx, dy, color.a), (2.0, 4.0, 0.5));
}

#[test]
fn mixed_length_motion_tracks_the_containing_block() {
    let mut e = engine(
        r#"<div id="bar"></div>"#,
        "body{margin:0} div{width:40px;height:10px;transition:width 1s linear}
         .wide{width:80%} .inset{width:calc(50% - 20px)}",
        400.0, 200.0,
    );
    let bar = by_id(&e, "bar");
    e.doc.set_attr(bar, "class", "wide");
    e.update(1.0);
    e.update(1.25);
    assert!(near(rect(&mut e, "bar")[2], 110.0));
    e.set_viewport(600.0, 200.0, 1.0);
    e.update(1.5);
    assert!(near(rect(&mut e, "bar")[2], 260.0));
    e.update(2.0);
    e.doc.set_attr(bar, "class", "inset");
    e.update(3.0);
    e.update(3.25);
    assert!(near(rect(&mut e, "bar")[2], 430.0));
}

#[test]
fn text_shadow_blurs_only_the_shadow_glyphs() {
    use rendrix_gfx::Item;
    let e = engine(
        "<div>H</div>",
        "body{margin:0;background:white}div{font: bold 50px sans-serif;line-height:70px;color:black;text-shadow:80px 0 12px red}",
        180.0, 80.0,
    );
    assert!(e.display_list().items.windows(4).any(|items| matches!(items,
        [Item::PushLayer(layer), Item::Text(_), Item::PopLayer, Item::Text(_)]
        if layer.filter == [rendrix_css::FilterOp::Blur(6.0)]
    )));
    let Some(img) = render_frame(&e) else { return };
    // A softened red halo extends to the left of the offset glyph's origin.
    assert!((0..70).any(|y| (72..80).any(|x| {
        let [r, g, _] = px(&img, 180, x, y);
        r > 245 && g < 250
    })));
}

#[test]
fn shape_outside_changes_line_insets_on_both_sides() {
    for (side, shape, first, middle) in [
        ("left", "circle(50%)", 90.0, 100.0),
        ("right", "ellipse(50% 50%)", 90.0, 100.0),
        ("left", "polygon(0 0,100% 0,0 100%)", 100.0, 60.0),
        ("right", "inset(20px 0 0 30px)", 0.0, 70.0),
    ] {
        let css = format!("body{{margin:0;line-height:20px}} #f{{width:100px;height:100px;float:{side};shape-outside:{shape}}}");
        let e = engine(r#"<div id="f"></div><div>Some text flows around the float.</div>"#, &css, 320.0, 220.0);
        let wrap = e.display_list().items.iter().find_map(|i| match i {
            rendrix_gfx::Item::Text(t) => t.content.float_wrap.as_ref(),
            _ => None,
        }).unwrap();
        let inset = |y| {
            let (l, r) = wrap.insets_at(y);
            if side == "left" { l } else { r }
        };
        assert!(near(inset(0.0), first), "{shape}: {wrap:?}");
        assert!(near(inset(40.0), middle), "{shape}: {wrap:?}");
        assert_eq!(inset(100.0), 0.0);
    }
}

#[test]
fn motion_path_uses_arc_length_and_rotates_hit_regions() {
    let mut e = engine(
        r#"<div id="dot"></div>"#,
        "body{margin:0} div{position:absolute;width:40px;height:10px;background:red;
         offset-path:path('M20 20 H120 V220');animation:travel 3s linear forwards}
         @keyframes travel{from{offset-distance:0px}to{offset-distance:100%}}",
        320.0, 300.0,
    );
    let dot = by_id(&e, "dot");
    e.update(0.5);
    assert_eq!(e.hit_test(85.0, 20.0), Some(dot));
    e.update(2.0);
    assert_eq!(e.hit_test(120.0, 135.0), Some(dot));
    assert_ne!(e.hit_test(135.0, 120.0), Some(dot));
    e.update(3.0);
    assert_eq!(e.hit_test(120.0, 220.0), Some(dot));
}

#[test]
fn curved_motion_and_closed_paths_support_fixed_rotation_and_wrapping() {
    let e = engine(
        r#"<div id="curve"></div><div id="loop"></div>"#,
        "body{margin:0}div{position:absolute;width:30px;height:6px;background:blue}
         #curve{offset-path:path('M20 20 Q120 220 220 20');offset-distance:50%;offset-rotate:90deg}
         #loop{offset-path:path('M10 10 h100 v100 h-100 Z');offset-distance:-25%;offset-rotate:0deg}",
        300.0, 240.0,
    );
    assert_eq!(e.hit_test(120.0, 132.0), Some(by_id(&e, "curve")));
    assert_eq!(e.hit_test(22.0, 110.0), Some(by_id(&e, "loop")));
}

#[test]
fn clamp_motion_resolves_each_endpoint_before_interpolating() {
    let mut e = engine(
        r#"<div id="bar"></div>"#,
        "body{margin:0} div{height:20px;width:clamp(180px,25%,300px);transition:width 1s linear}
         .wide{width:clamp(100px,90%,320px)}",
        400.0, 200.0,
    );
    let bar = by_id(&e, "bar");
    e.doc.set_attr(bar, "class", "wide");
    e.update(1.0);
    e.update(1.25);
    assert!(near(rect(&mut e, "bar")[2], 215.0));
    e.set_viewport(1000.0, 200.0, 1.0);
    e.update(1.5);
    assert!(near(rect(&mut e, "bar")[2], 285.0));
}

#[test]
fn ray_paths_resolve_against_the_parent_and_follow_distance() {
    let mut e = engine(
        r#"<section><div id="dot"></div></section>"#,
        "body{margin:0} section{position:relative;width:300px;height:200px}
         div{position:absolute;width:20px;height:10px;background:red;
             offset-path:ray(90deg sides contain at 20% 50%);transition:offset-distance 1s linear}
         .go{offset-distance:100%}",
        600.0, 400.0,
    );
    let dot = by_id(&e, "dot");
    assert_eq!(e.hit_test(60.0, 100.0), Some(dot));
    e.doc.set_attr(dot, "class", "go");
    e.update(1.0);
    e.update(1.5);
    assert_eq!(e.hit_test(175.0, 100.0), Some(dot));
    e.update(2.0);
    assert_eq!(e.hit_test(290.0, 100.0), Some(dot));
    e.doc.set_attr(dot, "style", "offset-path:ray(0deg);offset-distance:50%;transition:none");
    e.update(3.0);
    assert_eq!(e.hit_test(150.0, 58.0), Some(dot));
}

#[test]
fn ray_angle_keyframes_sweep_through_intermediate_positions() {
    let mut e = engine(
        r#"<div id="hand"></div>"#,
        "body{margin:0;height:200px} div{width:12px;height:12px;background:red;
         offset-distance:80%;animation:sweep 1s linear}
         @keyframes sweep{from{offset-path:ray(0deg)}to{offset-path:ray(180deg)}}",
        200.0, 200.0,
    );
    e.update(0.5);
    assert_eq!(e.hit_test(180.0, 100.0), Some(by_id(&e, "hand")));
}

#[test]
fn image_float_wrap_scales_alpha_rows_and_reacts_to_threshold_changes() {
    let image = image::RgbaImage::from_fn(4, 3, |x, y| {
        let alpha = match (x, y) {
            (0, 0) | (3, 2) => 255,
            (2, 0) => 100,
            _ => 0,
        };
        image::Rgba([0, 0, 0, alpha])
    });
    let mut png = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut assets = MapAssets::default();
    assets.0.insert("shape.png".into(), png);
    let doc = Document::parse(r#"<html><style>body{margin:0;line-height:20px}
        #f{float:left;width:100px;height:60px;shape-outside:url('shape.png')}</style>
        <body><div id="f"></div><div>Text around a silhouette.</div></body></html>"#);
    let mut e = Engine::with_document(doc, Box::new(assets));
    e.set_viewport(320.0, 200.0, 1.0);
    e.update(0.0);
    let inset = |e: &Engine, y| e.display_list().items.iter().find_map(|i| match i {
        rendrix_gfx::Item::Text(t) => t.content.float_wrap.as_ref().map(|w| w.insets_at(y).0),
        _ => None,
    }).unwrap();
    assert_eq!((inset(&e, 0.0), inset(&e, 20.0), inset(&e, 40.0)), (75.0, 0.0, 100.0));
    let f = by_id(&e, "f");
    e.doc.set_attr(f, "style", "shape-image-threshold:50%");
    e.update(1.0);
    assert_eq!(inset(&e, 0.0), 25.0);
    e.doc.set_attr(f, "style", "shape-outside:url(missing.png)");
    e.update(2.0);
    assert_eq!(inset(&e, 0.0), 100.0);
}
