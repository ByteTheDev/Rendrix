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
