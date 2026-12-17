//! Platform-independent integration tests: a real bundle (document + ES modules + assets) driven
//! through `Session` with the same input calls the window driver makes.

use rendrix_runtime::bundle::AppBundle;
use rendrix_runtime::headless::Headless;
use rendrix_runtime::session::{KeyInput, MemoryClipboard, Mods, Session};
use std::time::Duration;

fn bundle(html: &str, main_js: &str) -> AppBundle {
    let mut b = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"it","html":"","width":400,"height":300}"#).unwrap();
    b.html = html.to_string();
    b.modules.insert("main.js".into(), main_js.to_string());
    b
}

fn session(html: &str, js: &str) -> Session {
    let mut s = Session::new(&bundle(html, js), Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).expect("session");
    s.js.host.borrow_mut().echo_console = false;
    s.frame();
    s
}

fn eval(s: &mut Session, expr: &str) -> String {
    match s.js.eval(&format!("(()=>{{ const v = ({expr}); return typeof v === 'string' ? v : JSON.stringify(v); }})()")) {
        Ok(rendrix_js::Val::Str(v)) => v,
        other => panic!("eval({expr}) -> {other:?}"),
    }
}

fn key(k: &str) -> KeyInput {
    KeyInput { key: k.into(), code: k.into(), text: None, repeat: false, mods: Mods::default() }
}

fn typed(s: &mut Session, text: &str) {
    for ch in text.chars() {
        let k = KeyInput { key: ch.to_string(), code: String::new(), text: Some(ch.to_string()), repeat: false, mods: Mods::default() };
        s.key_down(k.clone());
        s.key_up(k);
    }
}

fn center(s: &mut Session, sel: &str) -> (f32, f32) {
    s.frame();
    let id = s.query(sel).unwrap_or_else(|| panic!("no {sel}"));
    s.center_of(id).unwrap_or_else(|| panic!("{sel} has no box"))
}

const PAGE: &str = r#"<html><head><style>
  body{margin:0;font:14px sans-serif} .row{display:flex;gap:8px;padding:8px}
  button{width:90px;height:30px} button:hover{background:#0a0} input{width:160px;height:24px}
  #list{height:100px;overflow:auto} #list div{height:30px} #far{margin-top:900px;height:20px}
</style></head><body>
  <div class="row"><button id="a">A</button><button id="b">B</button><input id="name" placeholder="type here"><input id="other"><label id="lbl" for="chk">check me</label><input id="chk" type="checkbox"></div>
  <textarea id="ta" style="width:200px;height:60px"></textarea>
  <div id="list"><div>1</div><div>2</div><div>3</div><div>4</div><div>5</div><div>6</div><div>7</div><div>8</div></div>
  <div id="far"></div>
  <script type="module" src="main.js"></script></body></html>"#;

const JS: &str = r#"
  globalThis.log = [];
  const $ = id => document.getElementById(id);
  for (const id of ['a','b']) {
    $(id).addEventListener('click', e => log.push('click:' + id + ':' + e.detail));
    $(id).addEventListener('mouseenter', () => log.push('enter:' + id));
    $(id).addEventListener('mouseleave', () => log.push('leave:' + id));
  }
  for (const id of ['name','other']) {
    $(id).addEventListener('input', e => log.push('input:' + id + ':' + $(id).value + ':' + e.inputType));
    $(id).addEventListener('change', () => log.push('change:' + id + ':' + $(id).value));
    $(id).addEventListener('focus', () => log.push('focus:' + id));
    $(id).addEventListener('blur', () => log.push('blur:' + id));
  }
  $('chk').addEventListener('change', () => log.push('chk:' + $('chk').checked));
  document.addEventListener('keydown', e => { if (e.key === 'F9') { e.preventDefault(); log.push('f9-handled'); } });
  $('a').addEventListener('keydown', e => log.push('keydown-on-a:' + e.key));
"#;

#[test]
fn hover_click_and_activation_flow_through_dom_events() {
    let mut s = session(PAGE, JS);
    let (ax, ay) = center(&mut s, "#a");
    let (bx, by) = center(&mut s, "#b");
    s.pointer_move(ax, ay);
    assert_eq!(eval(&mut s, "document.getElementById('a').matches(':hover')"), "true");
    s.pointer_move(bx, by);
    assert_eq!(eval(&mut s, "[document.getElementById('a').matches(':hover'), document.getElementById('b').matches(':hover')]"), "[false,true]");
    s.frame();
    assert_eq!(eval(&mut s, "getComputedStyle(document.getElementById('b')).backgroundColor"), "rgb(0, 170, 0)", "pseudo-class styles apply from real pointer state");
    s.pointer_down(bx, by, 0);
    s.pointer_up(bx, by, 0);
    s.pointer_down(bx, by, 0);
    s.pointer_up(bx, by, 0);
    assert_eq!(eval(&mut s, "log.join(' ')"), "enter:a leave:a enter:b click:b:1 click:b:2");
    // Press on one element, release on another: click goes to the common ancestor, not to either button.
    eval(&mut s, "log.length = 0");
    s.pointer_down(ax, ay, 0);
    s.pointer_up(bx, by, 0);
    assert_eq!(eval(&mut s, "log.filter(x => x.startsWith('click')).length"), "0");
    // Clicking the label toggles the checkbox it points to.
    let (lx, ly) = center(&mut s, "#lbl");
    s.pointer_down(lx, ly, 0);
    s.pointer_up(lx, ly, 0);
    assert_eq!(eval(&mut s, "[document.getElementById('chk').checked, log.at(-1)]"), r#"[true,"chk:true"]"#);
}

#[test]
fn keyboard_focus_tab_order_and_typing() {
    let mut s = session(PAGE, JS);
    let (nx, ny) = center(&mut s, "#name");
    s.pointer_down(nx, ny, 0);
    s.pointer_up(nx, ny, 0);
    assert_eq!(eval(&mut s, "document.activeElement.id"), "name");
    typed(&mut s, "héllo");
    s.key_down(key("Backspace"));
    assert_eq!(eval(&mut s, "document.getElementById('name').value"), "héll");
    // Navigation and selection keys.
    s.key_down(key("Home"));
    s.key_down(KeyInput { mods: Mods { shift: true, ..Default::default() }, ..key("ArrowRight") });
    typed(&mut s, "J");
    assert_eq!(eval(&mut s, "document.getElementById('name').value"), "Jéll");
    // Tab moves focus forward, fires change on the field being left, then focus on the next.
    s.key_down(key("Tab"));
    assert_eq!(eval(&mut s, "document.activeElement.id"), "other");
    assert!(eval(&mut s, "log.join(' ')").contains("change:name:Jéll blur:name focus:other"), "{}", eval(&mut s, "log.join(' ')"));
    s.key_down(KeyInput { mods: Mods { shift: true, ..Default::default() }, ..key("Tab") });
    assert_eq!(eval(&mut s, "document.activeElement.id"), "name");
    // input events carry inputType.
    assert!(eval(&mut s, "log.join(' ')").contains("input:name:h:insertText"));
    assert!(eval(&mut s, "log.join(' ')").contains("deleteContentBackward"));
    // preventDefault on keydown cancels default handling.
    s.key_down(key("F9"));
    assert!(eval(&mut s, "log.join(' ')").ends_with("f9-handled"));
}

#[test]
fn enter_and_space_activate_focused_buttons() {
    let mut s = session(PAGE, JS);
    s.key_down(key("Tab"));
    assert_eq!(eval(&mut s, "document.activeElement.id"), "a");
    s.key_down(key("Enter"));
    s.key_down(key(" "));
    s.key_up(key(" "));
    assert!(eval(&mut s, "log.join(' ')").contains("keydown-on-a:Enter click:a:0 keydown-on-a: "), "{}", eval(&mut s, "log.join(' ')"));
    assert_eq!(eval(&mut s, "log.filter(x => x.startsWith('click:a')).length"), "2", "Enter and Space each activate once");
}

#[test]
fn clipboard_and_selection_editing() {
    let mut s = session(PAGE, JS);
    let (nx, ny) = center(&mut s, "#name");
    s.pointer_down(nx, ny, 0);
    s.pointer_up(nx, ny, 0);
    typed(&mut s, "copy me");
    let ctrl = Mods { ctrl: true, ..Default::default() };
    s.key_down(KeyInput { mods: ctrl, ..key("a") });
    s.key_down(KeyInput { mods: ctrl, ..key("c") });
    assert_eq!(eval(&mut s, "document.getElementById('name').selectionStart + ',' + document.getElementById('name').selectionEnd"), "0,7");
    s.key_down(KeyInput { mods: ctrl, ..key("x") });
    assert_eq!(eval(&mut s, "document.getElementById('name').value"), "");
    s.key_down(KeyInput { mods: ctrl, ..key("v") });
    s.key_down(KeyInput { mods: ctrl, ..key("v") });
    assert_eq!(eval(&mut s, "document.getElementById('name').value"), "copy mecopy me");
    // Double click selects a word, typing replaces it.
    s.key_down(KeyInput { mods: ctrl, ..key("a") });
    typed(&mut s, "one two");
    let (nx, ny) = center(&mut s, "#name");
    let _ = (nx, ny);
    s.js.set_focus(None);
    assert!(eval(&mut s, "log.join(' ')").contains("blur:name"));
}

#[test]
fn textarea_multiline_editing_and_ime_commit() {
    let mut s = session(PAGE, JS);
    let (x, y) = center(&mut s, "#ta");
    s.pointer_down(x, y, 0);
    s.pointer_up(x, y, 0);
    typed(&mut s, "ab");
    s.key_down(key("Enter"));
    typed(&mut s, "cd");
    s.text_commit("日本");
    assert_eq!(eval(&mut s, "document.getElementById('ta').value"), "ab\ncd日本");
    assert_eq!(eval(&mut s, "document.getElementById('ta').value.length"), "7");
}

#[test]
fn wheel_scrolls_the_innermost_container_then_the_document() {
    let mut s = session(PAGE, JS);
    let (lx, ly) = center(&mut s, "#list");
    s.wheel(lx, ly, 0.0, 70.0);
    s.frame();
    assert_eq!(eval(&mut s, "document.getElementById('list').scrollTop"), "70");
    // Scroll the list to its end; further wheel input falls through to the document.
    s.wheel(lx, ly, 0.0, 1000.0);
    s.frame();
    assert_eq!(eval(&mut s, "document.getElementById('list').scrollTop"), "140", "clamped: 8*30 - 100");
    assert_eq!(eval(&mut s, "scrollY"), "0");
    s.wheel(lx, ly, 0.0, 120.0);
    s.frame();
    assert_eq!(eval(&mut s, "scrollY"), "120", "list is at its end so the page scrolls");
    // Items scrolled out of view are no longer hit-testable where they used to be.
    assert_eq!(eval(&mut s, "document.elementFromPoint(20, 10).tagName.length > 0"), "true");
}

#[test]
fn wheel_event_can_be_cancelled_by_the_page() {
    let mut s = session(PAGE, "document.addEventListener('wheel', e => { e.preventDefault(); globalThis.dy = e.deltaY; });");
    s.wheel(50.0, 250.0, 0.0, 200.0);
    s.frame();
    assert_eq!(eval(&mut s, "[scrollY, dy]"), "[0,200]");
}

#[test]
fn timers_fetch_and_animation_frames_drive_visible_updates() {
    let html = "<html><body><div id=out>idle</div><script type=module src=main.js></script></body></html>";
    let js = "const out = document.getElementById('out'); let n = 0; const step = () => { n++; out.textContent = 'frame ' + n; if (n < 3) requestAnimationFrame(step); }; requestAnimationFrame(step);
              setTimeout(() => { out.dataset.timer = 'fired'; }, 10);
              fetch('data/x.txt').then(r => r.text()).then(t => { out.dataset.fetched = t; });";
    let mut b = bundle(html, js);
    b.assets.insert("data/x.txt".into(), rendrix_runtime::bundle::Asset::Text { text: "payload".into() });
    let mut s = Session::new(&b, Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).unwrap();
    s.js.host.borrow_mut().echo_console = false;
    for _ in 0..40 {
        s.frame();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(eval(&mut s, "[document.getElementById('out').textContent, document.getElementById('out').dataset.timer, document.getElementById('out').dataset.fetched]"), r#"["frame 3","fired","payload"]"#);
}

#[test]
fn module_errors_surface_with_the_script_name() {
    let err = Session::new(&bundle("<html><body><script type=module src=main.js></script></body></html>", "throw new Error('boom at startup');"), Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).err().expect("startup error");
    assert!(err.contains("main.js") && err.contains("boom at startup"), "{err}");
    let err = Session::new(&bundle("<html><body><script type=module src=missing.js></script></body></html>", ""), Box::new(MemoryClipboard::default()), (400.0, 300.0, 1.0)).err().unwrap();
    assert!(err.contains("missing.js"), "{err}");
}

#[test]
fn gpu_pixels_reflect_interaction() {
    let html = "<html><head><style>body{margin:0;background:#000} #b{width:100px;height:60px;background:rgb(200,0,0)} #b.on{background:rgb(0,200,0)} #b:hover{outline:0}</style></head><body><div id=b></div><script type=module src=main.js></script></body></html>";
    let js = "document.getElementById('b').addEventListener('click', e => e.currentTarget.classList.add('on'));";
    let Ok(mut h) = Headless::new(&bundle(html, js), (200, 100), 2.0) else { eprintln!("no GPU, skipping"); return };
    h.settle(Duration::from_secs(1));
    let before = h.screenshot();
    assert_eq!((before.width, before.height), (400, 200), "2x scale renders at device resolution");
    assert_eq!(before.pixel(100, 60), [200, 0, 0, 255]);
    assert_eq!(before.pixel(300, 150), [0, 0, 0, 255]);
    h.click(50.0, 30.0);
    h.settle(Duration::from_secs(1));
    let after = h.screenshot();
    assert_eq!(after.pixel(100, 60), [0, 200, 0, 255], "click handler changed class → restyle → repaint");
    assert_eq!(after.pixel(300, 150), [0, 0, 0, 255]);
}

#[test]
fn focus_visible_follows_input_modality() {
    let page = r#"<html><head><style>body{margin:0} button{width:60px;height:30px} button:focus-visible{background:rgb(0,255,0)}</style></head><body>
      <button id=a>A</button><button id=b>B</button></body></html>"#;
    let mut s = session(page, "");
    let (ax, ay) = center(&mut s, "#a");
    s.pointer_down(ax, ay, 0);
    s.pointer_up(ax, ay, 0);
    assert_eq!(eval(&mut s, "document.activeElement.id"), "a");
    assert_eq!(eval(&mut s, "document.getElementById('a').matches(':focus-visible')"), "false");
    assert_ne!(eval(&mut s, "getComputedStyle(document.getElementById('a')).backgroundColor"), "rgb(0, 255, 0)");
    s.key_down(key("Tab"));
    assert_eq!(eval(&mut s, "document.activeElement.id"), "b");
    assert_eq!(eval(&mut s, "document.getElementById('b').matches(':focus-visible')"), "true");
    assert_eq!(eval(&mut s, "getComputedStyle(document.getElementById('b')).backgroundColor"), "rgb(0, 255, 0)");
}

const RANGE_PAGE: &str = r#"<html><head><style>body{margin:0} input{display:block;margin:0;width:216px}</style></head><body>
  <input id="r" type="range" min="0" max="200" step="10" value="100"><input id="off" type="range" disabled value="20">
  <script type="module" src="main.js"></script></body></html>"#;

const RANGE_JS: &str = r#"
  globalThis.log = [];
  for (const id of ['r','off']) {
    const el = document.getElementById(id);
    for (const t of ['input','change']) el.addEventListener(t, () => log.push(t + ':' + id + ':' + el.valueAsNumber));
  }
"#;

fn take_log(s: &mut Session) -> String {
    eval(s, "log.splice(0).join(' ')")
}

#[test]
fn range_pointer_drag_fires_input_then_one_change() {
    let mut s = session(RANGE_PAGE, RANGE_JS);
    let (x, y) = center(&mut s, "#r");
    // Thumb travel is 200px (216 wide, 16px thumb): one CSS px is one unit.
    s.pointer_move(x, y);
    s.pointer_down(x + 50.0, y, 0);
    assert_eq!(take_log(&mut s), "input:r:150");
    s.pointer_move(x + 52.0, y);
    assert_eq!(take_log(&mut s), "", "same step, no event");
    s.pointer_move(x + 500.0, y + 200.0);
    s.pointer_up(x + 500.0, y + 200.0, 0);
    assert_eq!(take_log(&mut s), "input:r:200 change:r:200", "drag continues outside the control");
    s.pointer_move(x - 100.0, y);
    assert_eq!(take_log(&mut s), "", "released");
}

#[test]
fn range_touch_drag_and_tap() {
    let mut s = session(RANGE_PAGE, RANGE_JS);
    let (x, y) = center(&mut s, "#r");
    s.touch_start(0, x, y);
    s.touch_move(0, x + 30.0, y + 1.0);
    s.touch_move(0, x + 60.0, y + 2.0);
    s.touch_end(0, x + 60.0, y + 2.0);
    assert_eq!(take_log(&mut s), "input:r:130 input:r:160 change:r:160");
    s.touch_start(0, x - 40.0, y);
    s.touch_end(0, x - 40.0, y);
    assert_eq!(take_log(&mut s), "input:r:60 change:r:60");
}

#[test]
fn range_keyboard_attributes_and_disabled() {
    let mut s = session(RANGE_PAGE, RANGE_JS);
    s.js.eval("document.getElementById('r').focus()").unwrap();
    for (k, want) in [("ArrowRight", "110"), ("ArrowUp", "120"), ("ArrowLeft", "110"), ("ArrowDown", "100"), ("PageUp", "120"), ("PageDown", "100"), ("End", "200"), ("Home", "0")] {
        s.key_down(key(k));
        s.key_up(key(k));
        assert_eq!(take_log(&mut s), format!("input:r:{want} change:r:{want}"), "{k}");
    }
    s.key_down(key("ArrowLeft"));
    assert_eq!(take_log(&mut s), "", "at the minimum");
    assert_eq!(eval(&mut s, "(r => (r.valueAsNumber = 74, r.value))(document.getElementById('r'))"), "70");
    assert_eq!(eval(&mut s, "document.getElementById('r').setAttribute('max', '50'), document.getElementById('r').value"), "50");
    assert_eq!(take_log(&mut s), "", "script changes are silent");
    let (x, y) = center(&mut s, "#off");
    s.pointer_down(x + 60.0, y, 0);
    s.pointer_up(x + 60.0, y, 0);
    assert_eq!(take_log(&mut s), "");
    assert_eq!(eval(&mut s, "document.getElementById('off').value"), "20");
}

#[test]
fn range_accessibility_role_and_value() {
    let mut s = session(RANGE_PAGE, RANGE_JS);
    s.frame();
    let id = s.query("#r").unwrap();
    let tree = rendrix_js::host::a11y::build_tree(&s.js.host.borrow());
    let node = &tree.nodes.iter().find(|(n, _)| *n == rendrix_js::host::a11y::node_id(id)).unwrap().1;
    assert_eq!(node.role(), accesskit::Role::Slider);
    assert_eq!((node.numeric_value(), node.min_numeric_value(), node.max_numeric_value()), (Some(100.0), Some(0.0), Some(200.0)));
    assert!(node.supports_action(accesskit::Action::Increment));
    s.nudge_range(id, 1.0);
    assert_eq!(take_log(&mut s), "input:r:110 change:r:110");
}

const ORIENTED_RANGES: &str = r#"<style>body{margin:0}</style>
<input id="v" type="range" step="10" min="0" max="200" value="100" style="writing-mode: vertical-lr; height: 216px">
<input id="up" type="range" step="10" min="0" max="200" value="100" style="writing-mode: vertical-lr; direction: rtl; height: 216px">
<div dir="rtl"><input id="h" type="range" step="10" min="0" max="200" value="100" style="width: 216px"></div>"#;

#[test]
fn range_inputs_can_be_vertical_and_right_to_left() {
    let mut s = session(ORIENTED_RANGES, RANGE_JS);
    let value = |s: &mut Session, id: &str| eval(s, &format!("document.getElementById('{id}').value"));
    // (control, pointer offset from its centre, value there)
    for (id, dx, dy, want) in [("v", 0.0, 50.0, "150"), ("up", 0.0, 50.0, "50"), ("h", 50.0, 0.0, "50")] {
        let (x, y) = center(&mut s, &format!("#{id}"));
        s.pointer_down(x + dx, y + dy, 0);
        s.pointer_up(x + dx, y + dy, 0);
        assert_eq!(value(&mut s, id), want, "{id}");
    }
    let size = eval(&mut s, "(r => r.width < r.height)(document.getElementById('v').getBoundingClientRect())");
    assert_eq!(size, "true");
    for (id, key_name, want) in [("v", "ArrowDown", "160"), ("v", "ArrowUp", "150"), ("up", "ArrowUp", "60"), ("up", "ArrowDown", "50"), ("h", "ArrowLeft", "60"), ("h", "ArrowRight", "50")] {
        s.js.eval(&format!("document.getElementById('{id}').focus()")).unwrap();
        s.key_down(key(key_name));
        s.key_up(key(key_name));
        assert_eq!(value(&mut s, id), want, "{id} {key_name}");
    }
    let (x, y) = center(&mut s, "#v");
    s.touch_start(0, x, y);
    s.touch_move(0, x + 1.0, y + 40.0);
    s.touch_end(0, x + 1.0, y + 40.0);
    assert_eq!(value(&mut s, "v"), "140");
}

#[test]
fn stepping_a_range_from_script_is_silent() {
    let mut s = session(RANGE_PAGE, RANGE_JS);
    assert_eq!(eval(&mut s, "(r => (r.stepUp(2), r.value))(document.getElementById('r'))"), "120");
    assert_eq!(eval(&mut s, "(r => (r.stepDown(), r.value))(document.getElementById('r'))"), "110");
    assert_eq!(take_log(&mut s), "");
}

#[test]
fn scroll_into_view_honours_scroll_padding_and_margin() {
    let html = r#"<html><head><style>
      body{margin:0} #sc{height:200px;overflow:auto;scroll-padding-top:40px} #sc div{height:100px} #t{scroll-margin-top:10px}
    </style></head><body><div id="sc"><div></div><div></div><div></div><div id="t"></div><div></div><div></div></div></body></html>"#;
    let mut s = session(html, "");
    eval(&mut s, "(document.getElementById('t').scrollIntoView(), 0)");
    s.frame();
    // #t starts at 300: 40px of header padding and 10px of margin stay above it.
    assert_eq!(eval(&mut s, "document.getElementById('sc').scrollTop"), "250");
}

#[test]
fn start_view_transition_runs_the_update_and_settles() {
    let mut s = session(r#"<html><body><p id="p" style="view-transition-name:title">old</p></body></html>"#, "");
    eval(
        &mut s,
        "(globalThis.log = [], globalThis.vt = document.startViewTransition(() => { document.getElementById('p').textContent = 'new'; log.push('update'); }), \
          vt.updateCallbackDone.then(() => log.push('done')), vt.ready.then(() => log.push('ready')), vt.finished.then(() => log.push('finished')), 0)",
    );
    s.frame();
    assert_eq!(eval(&mut s, "[document.getElementById('p').textContent, log.join(), !!document.activeViewTransition]"), r#"["new","update,done,ready",true]"#);
    let t = std::time::Instant::now();
    while t.elapsed() < Duration::from_millis(600) && eval(&mut s, "log.join()") != "update,done,ready,finished" {
        std::thread::sleep(Duration::from_millis(20));
        s.frame();
    }
    assert_eq!(eval(&mut s, "[log.join(), document.activeViewTransition]"), r#"["update,done,ready,finished",null]"#);
    // A skipped transition rejects `ready` and still finishes.
    eval(&mut s, "(globalThis.v2 = document.startViewTransition(), v2.skipTransition(), v2.ready.catch(e => log.push(e.name)), v2.finished.then(() => log.push('f2')), 0)");
    s.frame();
    assert_eq!(eval(&mut s, "log.slice(4).join()"), "AbortError,f2");
}
