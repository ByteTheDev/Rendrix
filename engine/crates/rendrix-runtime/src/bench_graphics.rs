//! `rendrix-runtime bench graphics`: canvases, effects, compositing and compute.
//!
//! Each scenario is a small application with a global `step(i)`; a frame is `step`, the engine's
//! frame, and rendering until the GPU has finished, so nothing is hidden in a queue. The numbers
//! are wall-clock on this machine. Scenarios marked `*` use APIs that 0.6.6 does not have.

use crate::bundle::AppBundle;
use crate::headless::Headless;
use rendrix_js::Val;
use std::time::{Duration, Instant};

struct Scenario {
    name: &'static str,
    size: (u32, u32),
    html: &'static str,
    js: String,
}

/// `count` small shapes of every kind, all moving.
fn shapes(id: &str, count: usize) -> String {
    format!(
        "const {id} = document.getElementById('{id}').getContext('2d'), {id}w = {id}.canvas.width, {id}h = {id}.canvas.height;
         const colours = ['#e11d48', '#0ea5e9', '#22c55e', '#f59e0b', '#8b5cf680'];
         function draw_{id}(f) {{
           const g = {id}; g.fillStyle = '#101418'; g.fillRect(0, 0, {id}w, {id}h);
           for (let i = 0; i < {count}; i++) {{
             const x = (i * 97 + f * 3) % {id}w, y = (i * 61 + f) % {id}h;
             g.fillStyle = colours[i % 5];
             if (i % 4 === 0) {{ g.beginPath(); g.arc(x, y, 4, 0, 6.2832); g.fill(); }}
             else if (i % 4 === 1) {{ g.strokeStyle = g.fillStyle; g.beginPath(); g.moveTo(x, y); g.lineTo(x + 9, y + 6); g.stroke(); }}
             else g.fillRect(x, y, 7, 5);
           }}
         }}"
    )
}

const CARDS: &str = "<style>body{margin:0;background:#0f172a;color:#e2e8f0;font:14px sans-serif}
  .card{position:absolute;width:300px;height:180px;padding:12px;border-radius:14px;overflow:hidden;opacity:.85;background:linear-gradient(120deg,#334155,#0ea5e9);box-shadow:0 12px 30px rgba(0,0,0,.5)}
  .blur{filter:blur(3px)}</style><div id=root></div>";

fn cards(step: &str) -> String {
    format!(
        "let html = ''; for (let i = 0; i < 40; i++) html += `<div class=\"card ${{i % 8 ? '' : 'blur'}}\" id=c${{i}} style=\"left:${{(i % 8) * 120}}px;top:${{(i / 8 | 0) * 130}}px\"><h3>Card ${{i}}</h3><p>Some text that takes a couple of lines to lay out in this card.</p></div>`;
         document.getElementById('root').innerHTML = html; const tag = document.getElementById('c39').querySelector('h3');
         globalThis.step = i => {{ {step} }};"
    )
}

fn scenarios() -> Vec<Scenario> {
    let canvas = "<style>body{margin:0}canvas{display:block}</style><canvas id=a width=1280 height=720></canvas>";
    let large = "<style>body{margin:0}canvas{display:block}</style><canvas id=a width=1920 height=1080></canvas>";
    vec![
        Scenario { name: "canvas 2d: 10,000 shapes", size: (1280, 720), html: canvas, js: shapes("a", 10_000) + "; globalThis.step = draw_a;" },
        Scenario { name: "canvas 2d: 50,000 shapes", size: (1280, 720), html: canvas, js: shapes("a", 50_000) + "; globalThis.step = draw_a;" },
        Scenario {
            name: "canvas 2d: 1920x1080, 60 large gradients",
            size: (1920, 1080),
            html: large,
            js: "const g = document.getElementById('a').getContext('2d');
                 globalThis.step = f => { g.clearRect(0, 0, 1920, 1080); for (let i = 0; i < 60; i++) {
                   const x = (i * 311 + f * 5) % 1920, y = (i * 173 + f * 2) % 1080, r = g.createRadialGradient(x, y, 10, x, y, 220);
                   r.addColorStop(0, i % 2 ? '#38bdf8c0' : '#f472b6c0'); r.addColorStop(1, 'transparent'); g.fillStyle = r; g.fillRect(x - 220, y - 220, 440, 440); } };"
                .into(),
        },
        Scenario {
            name: "canvas 2d: one small change in 1920x1080",
            size: (1920, 1080),
            html: large,
            js: "const g = document.getElementById('a').getContext('2d'); g.fillStyle = '#123'; g.fillRect(0, 0, 1920, 1080);
                 globalThis.step = f => { g.fillStyle = f % 2 ? '#f00' : '#0f0'; g.fillRect((f * 13) % 1900, 500, 12, 12); };"
                .into(),
        },
        Scenario {
            name: "canvas 2d: putImageData 512x512",
            size: (1280, 720),
            html: canvas,
            js: "const g = document.getElementById('a').getContext('2d'), d = g.createImageData(512, 512); d.data.fill(255);
                 globalThis.step = f => { d.data[(f * 4) % 1000] = f; g.putImageData(d, 20, 20); };"
                .into(),
        },
        Scenario {
            name: "canvas 2d: text, 1,000 labels",
            size: (1280, 720),
            html: canvas,
            js: "const g = document.getElementById('a').getContext('2d'); g.font = '12px sans-serif';
                 globalThis.step = f => { g.clearRect(0, 0, 1280, 720); g.fillStyle = '#111'; for (let i = 0; i < 1000; i++) g.fillText('Item ' + (i % 50), (i * 83 + f) % 1240, (i * 37) % 710); };"
                .into(),
        },
        Scenario {
            name: "4 canvases, 1,000 shapes each",
            size: (1280, 720),
            html: "<style>body{margin:0}canvas{display:block;float:left}</style><canvas id=a width=600 height=340></canvas><canvas id=b width=600 height=340></canvas><canvas id=c width=600 height=340></canvas><canvas id=d width=600 height=340></canvas>",
            js: format!("{{ {} globalThis.da = draw_a; }} {{ {} globalThis.db = draw_b; }} {{ {} globalThis.dc = draw_c; }} {{ {} globalThis.dd = draw_d; }} globalThis.step = f => {{ da(f); db(f); dc(f); dd(f); }};", shapes("a", 1000), shapes("b", 1000), shapes("c", 1000), shapes("d", 1000)),
        },
        Scenario {
            name: "* 3d alone, 600x340",
            size: (1280, 720),
            html: "<canvas id=s data-3d width=600 height=340></canvas>",
            js: "const mesh = { geo: { kind: 'box', size: 1.6 }, material: { color: [0.3, 0.7, 1, 1] }, transform: { rotEulerDeg: [20, 0, 0] } };
                 const scene = RendrixScene.createScene(document.getElementById('s'), { camera: { fovY: 45, position: [0, 0, 5], lookAt: [0, 0, 0] }, meshes: [mesh], lights: [{ kind: 'dir', dir: [0.3, -0.6, -1], color: [1, 1, 1], intensity: 1 }] });
                 globalThis.step = f => { scene.desc.meshes[0].transform.rotEulerDeg = [20, f * 4 % 360, 0]; scene.update(scene.desc); };"
                .into(),
        },
        Scenario {
            name: "mixed DOM, canvas 2d and 3d",
            size: (1280, 720),
            html: "<style>body{margin:0;font:14px sans-serif}canvas{display:block;float:left}</style><canvas id=a width=600 height=340></canvas><canvas id=s data-3d width=600 height=340></canvas><div id=list style='clear:both'></div>",
            js: shapes("a", 1000)
                + "; const mesh = { geo: { kind: 'box', size: 1.6 }, material: { color: [0.3, 0.7, 1, 1] }, transform: { rotEulerDeg: [20, 0, 0] } };
                 const scene = RendrixScene.createScene(document.getElementById('s'), { camera: { fovY: 45, position: [0, 0, 5], lookAt: [0, 0, 0] }, meshes: [mesh], lights: [{ kind: 'dir', dir: [0.3, -0.6, -1], color: [1, 1, 1], intensity: 1 }] });
                 const list = document.getElementById('list'); for (let i = 0; i < 40; i++) list.appendChild(document.createElement('p')).textContent = 'row ' + i;
                 globalThis.step = f => { draw_a(f); scene.desc.meshes[0].transform.rotEulerDeg = [20, f * 4 % 360, 0]; scene.update(scene.desc); list.children[f % 40].textContent = 'row ' + f; };",
        },
        Scenario { name: "40 translucent cards, one changes", size: (1280, 720), html: CARDS, js: cards("tag.textContent = 'Card ' + i") },
        Scenario { name: "40 translucent cards, all fade", size: (1280, 720), html: CARDS, js: cards("for (let k = 0; k < 40; k++) document.getElementById('c' + k).style.opacity = 0.5 + ((i + k) % 40) / 100") },
        Scenario { name: "40 translucent cards, idle", size: (1280, 720), html: CARDS, js: cards("") },
        Scenario {
            name: "* webgpu: compute over 1M floats + readback",
            size: (320, 200),
            html: "",
            js: "if (globalThis.rendrix && rendrix.gfx && rendrix.gfx.supported) {
                   const k = rendrix.gfx.createCompute({ code: `@group(0) @binding(0) var<storage, read_write> d: array<f32>;
                     @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) { var x = d[id.x]; for (var i = 0; i < 64; i++) { x = x * 1.0001 + 0.5; } d[id.x] = x; }` });
                   const data = new Float32Array(1 << 20); let busy = false; globalThis.done = 0;
                   globalThis.step = f => { if (!busy) { busy = true; k.run(data.length / 64, [data]).then(() => { busy = false; done++; }); } };
                 }"
            .into(),
        },
        Scenario {
            name: "* webgpu: 100,000 instances",
            size: (1280, 720),
            html: canvas,
            js: "if (navigator.gpu) (async () => {
                   const device = await (await navigator.gpu.requestAdapter()).requestDevice(), ctx = document.getElementById('a').getContext('webgpu'), format = navigator.gpu.getPreferredCanvasFormat();
                   ctx.configure({ device, format });
                   const module = device.createShaderModule({ code: `@group(0) @binding(0) var<uniform> t: vec4f;
                     @vertex fn vs(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> @builtin(position) vec4f { let f = f32(i); let p = vec2f(fract(f * 0.618 + t.x) * 2 - 1, fract(f * 0.414) * 2 - 1); return vec4f(p + vec2f(f32(v & 1u), f32(v >> 1u)) * 0.006, 0, 1); }
                     @fragment fn fs() -> @location(0) vec4f { return vec4f(0.2, 0.7, 1, 1); }` });
                   const pipeline = device.createRenderPipeline({ layout: 'auto', vertex: { module }, fragment: { module, targets: [{ format }] }, primitive: { topology: 'triangle-strip' } });
                   const u = device.createBuffer({ size: 16, usage: 72 }), group = device.createBindGroup({ layout: pipeline.getBindGroupLayout(0), entries: [{ binding: 0, resource: { buffer: u } }] });
                   globalThis.step = f => { device.queue.writeBuffer(u, 0, new Float32Array([f * 0.001, 0, 0, 0])); const e = device.createCommandEncoder(), p = e.beginRenderPass({ colorAttachments: [{ view: ctx.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store' }] });
                     p.setPipeline(pipeline); p.setBindGroup(0, group); p.draw(4, 100000); p.end(); device.queue.submit([e.finish()]); };
                 })();"
            .into(),
        },
        Scenario {
            name: "* gfx: animated shader on 8 elements",
            size: (1280, 720),
            html: "<style>div{width:300px;height:160px;float:left;background:#334155}</style><div></div><div></div><div></div><div></div><div></div><div></div><div></div><div></div>",
            js: "if (globalThis.rendrix && rendrix.gfx && rendrix.gfx.supported) {
                   const s = rendrix.gfx.createShader({ code: 'fn effect(in: EffectInput) -> vec4f { let c = sampleContent(in.uv); return vec4f(c.rgb + 0.2 * sin(in.uv.x * 20.0 + in.time), c.a); }' });
                   for (const d of document.querySelectorAll('div')) s.apply(d); globalThis.step = f => {};
                 }"
            .into(),
        },
    ]
}

fn bundle(s: &Scenario) -> AppBundle {
    let mut b = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"bench-graphics","html":"","width":1280,"height":720}"#).unwrap();
    // Set up from a frame, when the GPU is attached.
    b.html = format!("{}<script type=module src=main.js></script>", s.html);
    b.modules.insert("main.js".into(), format!("requestAnimationFrame(() => {{ {} }});", s.js));
    b
}

fn at(sorted: &[f64], q: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

fn number(h: &mut Headless, js: &str) -> f64 {
    match h.session.js.eval(js) {
        Ok(Val::Num(n)) => n,
        _ => f64::NAN,
    }
}

pub fn run(only: Option<&str>) -> Result<(), String> {
    println!("{:<44} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>6} {:>6} {:>8}", "scenario", "median", "p95", "p99", "script", "engine", "render", "draws", "passes", "tex MB");
    let mut rows = Vec::new();
    for s in scenarios() {
        if only.is_some_and(|o| !s.name.contains(o)) {
            continue;
        }
        let mut h = Headless::new(&bundle(&s), s.size, 1.0)?;
        h.settle(Duration::from_millis(300));
        h.render_timed();
        if !matches!(h.session.js.eval("typeof step === 'function'"), Ok(Val::Bool(true))) {
            println!("{:<44} not available", s.name);
            continue;
        }
        let (mut total, mut script, mut engine, mut render) = (vec![], vec![], vec![], vec![]);
        let begin = Instant::now();
        let mut i = 0;
        // Ten frames to warm up, then up to 200 or five seconds, whichever comes first.
        while total.len() < 200 && (total.len() < 20 || begin.elapsed() < Duration::from_secs(5)) {
            let t = Instant::now();
            h.session.js.eval(&format!("step({i})")).map_err(|e| format!("{}: {e}", s.name))?;
            let a = t.elapsed();
            h.session.frame();
            let b = t.elapsed();
            h.render_timed();
            let c = t.elapsed();
            i += 1;
            if i > 10 {
                let ms = |d: Duration| d.as_secs_f64() * 1000.0;
                total.push(ms(c));
                script.push(ms(a));
                engine.push(ms(b - a));
                render.push(ms(c - b));
            }
        }
        for v in [&mut total, &mut script, &mut engine, &mut render] {
            v.sort_by(f64::total_cmp);
        }
        let (draws, passes, mb) = frame_counters(&h);
        let q = [at(&total, 0.5), at(&total, 0.95), at(&total, 0.99), at(&script, 0.5), at(&engine, 0.5), at(&render, 0.5)];
        println!("{:<44} {:>8.2} {:>8.2} {:>8.2} {:>8.2} {:>8.2} {:>8.2} {:>6} {:>6} {:>8.1}", s.name, q[0], q[1], q[2], q[3], q[4], q[5], draws, passes, mb);
        if s.name.contains("compute") {
            println!("{:<44} {} of {} dispatches finished within the frames measured", "", number(&mut h, "done"), i);
        }
        rows.push(format!("csv,{},{:.3},{:.3},{:.3},{:.3},{:.3},{:.3},{},{},{:.1}", s.name.replace(',', ""), q[0], q[1], q[2], q[3], q[4], q[5], draws, passes, mb));
    }
    if only.is_none() {
        let s = Scenario { name: "", size: (320, 200), html: "<p>hello</p>", js: "document.body.append('x')".into() };
        let mut t: Vec<f64> = (0..12)
            .map(|_| {
                let t = Instant::now();
                let mut h = Headless::new(&bundle(&s), s.size, 1.0).unwrap();
                h.session.frame();
                h.render_timed();
                drop(h);
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        t.remove(0);
        t.sort_by(f64::total_cmp);
        println!("{:<44} {:>8.2} {:>8.2}", "create, draw and destroy a session", at(&t, 0.5), at(&t, 0.95));
        rows.push(format!("csv,create draw and destroy a session,{:.3},{:.3}", at(&t, 0.5), at(&t, 0.95)));
    }
    println!("\ntimes in ms; script = step(), engine = style/layout/paint and script callbacks, render = GPU submission and completion\ncsv,name,median,p95,p99,script,engine,render,draws,passes,texture_mb");
    rows.iter().for_each(|r| println!("{r}"));
    Ok(())
}

fn frame_counters(h: &Headless) -> (usize, usize, f64) {
    let (f, bytes) = h.frame_stats();
    (f.draws, f.passes, bytes as f64 / 1048576.0)
}
