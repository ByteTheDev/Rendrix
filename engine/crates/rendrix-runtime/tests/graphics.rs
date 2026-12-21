//! Canvas 2D command batching, WebGPU and `rendrix.gfx` through the public JavaScript API, checked
//! on real pixels. Tests that need a GPU skip when the machine has no adapter.

use rendrix_js::Val;
use rendrix_runtime::bundle::AppBundle;
use rendrix_runtime::headless::Headless;
use rendrix_runtime::session::{MemoryClipboard, Session};
use std::time::Duration;

const PAGE: &str = "<style>body{margin:0;background:#fff}canvas,div{display:block}</style>";

fn bundle(html: &str) -> AppBundle {
    let mut b = AppBundle::from_json(r#"{"format":"rendrix-app/1","name":"gfx","html":"","width":256,"height":256}"#).unwrap();
    b.html = format!("{PAGE}{html}");
    b
}

fn app(html: &str) -> Option<Headless> {
    if rendrix_gfx::GpuContext::headless().is_err() {
        eprintln!("no GPU adapter, skipping");
        return None;
    }
    Some(Headless::new(&bundle(html), (256, 256), 1.0).unwrap())
}

/// Run an async function body and return what it resolves to as a string.
fn run(h: &mut Headless, body: &str) -> String {
    h.session
        .js
        .run_script("test", &format!("globalThis.out = undefined; (async () => {{ {body} }})().then(v => {{ out = typeof v === 'string' ? v : JSON.stringify(v) ?? 'undefined'; }}, e => {{ out = 'threw ' + e.name + ': ' + e.message; }});"))
        .unwrap();
    for _ in 0..500 {
        if let Ok(Val::Str(s)) = h.session.js.eval("out") {
            return s;
        }
        h.wait(4);
    }
    panic!("the test script never finished; errors: {:?}", h.session.js.take_errors());
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2)
}

#[track_caller]
fn pixel(h: &mut Headless, x: u32, y: u32, want: [u8; 4]) {
    let got = h.screenshot().pixel(x, y);
    assert!(near(got, want), "pixel {x},{y}: {got:?}, expected {want:?}; errors {:?}", h.session.js.take_errors());
}

const DEVICE: &str = "const adapter = await navigator.gpu.requestAdapter(); const device = await adapter.requestDevice(); const queue = device.queue;";

// ---------------------------------------------------------------------------------------------
// Canvas 2D command stream
// ---------------------------------------------------------------------------------------------

fn cpu_session(html: &str) -> Session {
    let mut s = Session::new(&bundle(html), Box::new(MemoryClipboard::default()), (256.0, 256.0, 1.0)).unwrap();
    s.frame();
    s
}

fn eval(s: &mut Session, js: &str) -> String {
    match s.js.eval(&format!("String((() => {{ {js} }})())")) {
        Ok(Val::Str(v)) => v,
        other => panic!("{js}: {other:?}"),
    }
}

#[test]
fn queued_draws_are_visible_to_every_synchronous_read() {
    let mut s = cpu_session("<canvas id=c width=16 height=16></canvas>");
    let out = eval(
        &mut s,
        "const c = document.getElementById('c'), g = c.getContext('2d');
         g.fillStyle = 'red'; g.fillRect(0, 0, 8, 16);
         const a = [...g.getImageData(1, 1, 1, 1).data];
         g.save(); g.translate(8, 0); g.fillStyle = '#00f'; g.beginPath(); g.rect(0, 0, 8, 16); g.fill(); g.restore();
         const b = [...g.getImageData(9, 1, 1, 1).data];
         const d = document.createElement('canvas'); d.width = d.height = 16;
         const e = d.getContext('2d'); e.drawImage(c, 0, 0);
         return JSON.stringify([a, b, [...e.getImageData(9, 1, 1, 1).data], g.fillStyle, c.toDataURL().length > 60]);",
    );
    assert_eq!(out, "[[255,0,0,255],[0,0,255,255],[0,0,255,255],\"red\",true]");
}

#[test]
fn resizing_a_canvas_clears_it_and_resets_its_context() {
    let mut s = cpu_session("<canvas id=c width=16 height=16></canvas>");
    let out = eval(
        &mut s,
        "const c = document.getElementById('c'), g = c.getContext('2d');
         const at = () => [...g.getImageData(1, 1, 1, 1).data].join();
         const out = [];
         for (const f of [() => { c.width = 16; }, () => c.setAttribute('height', '16'), () => c.setAttribute('width', '20')]) {
           g.fillStyle = 'red'; g.lineWidth = 5; g.scale(3, 3); g.fillRect(0, 0, 16, 16); f();
           out.push(at(), g.fillStyle, g.lineWidth);
           g.fillRect(1, 1, 1, 1); out.push(at());
         }
         return out.join('|');",
    );
    assert_eq!(out, ["0,0,0,0|#000000|1|0,0,0,255"; 3].join("|"));
}

#[test]
fn invalid_canvas_arguments_are_ignored_or_thrown_like_the_platform() {
    let mut s = cpu_session("<canvas id=c width=16 height=16></canvas>");
    let out = eval(
        &mut s,
        "const g = document.getElementById('c').getContext('2d'), out = [];
         const name = f => { try { f(); return 'ok'; } catch (e) { return e.name; } };
         g.fillStyle = 'lime'; g.fillStyle = 'not a colour'; g.font = 'nonsense'; g.lineWidth = -1; g.globalAlpha = 2; g.globalCompositeOperation = 'bogus';
         out.push(g.fillStyle, g.font, g.lineWidth, g.globalAlpha, g.globalCompositeOperation);
         g.fillRect(NaN, 0, 4, 4); g.lineTo(Infinity, 1);
         out.push([...g.getImageData(0, 0, 1, 1).data].join());
         out.push(name(() => g.arc(0, 0, -1, 0, 1)), name(() => new Path2D().ellipse(0, 0, 1, -1, 0, 0, 1)), name(() => g.roundRect(0, 0, 1, 1, -1)), name(() => g.getImageData(0, 0, 0, 1)));
         const gr = g.createLinearGradient(0, 0, 16, 0); gr.addColorStop(0, 'nope');
         g.fillStyle = gr; out.push(g.fillStyle);
         return out.join('|');",
    );
    assert_eq!(out, "lime|10px sans-serif|1|1|source-over|0,0,0,0|IndexSizeError|IndexSizeError|RangeError|IndexSizeError|lime");
}

#[test]
fn a_value_of_that_draws_cannot_corrupt_the_command_stream() {
    let mut s = cpu_session("<canvas id=c width=16 height=16></canvas>");
    let out = eval(
        &mut s,
        "const g = document.getElementById('c').getContext('2d');
         g.fillStyle = 'red';
         g.fillRect({ valueOf() { g.fillRect(0, 0, 2, 2); return 8; } }, 8, 4, 4);
         return [[...g.getImageData(1, 1, 1, 1).data], [...g.getImageData(9, 9, 1, 1).data], [...g.getImageData(5, 5, 1, 1).data]].join('|');",
    );
    assert_eq!(out, "255,0,0,255|255,0,0,255|0,0,0,0");
}

#[test]
fn curves_round_rects_and_path2d_share_one_path_language() {
    let mut s = cpu_session("<canvas id=c width=64 height=64></canvas>");
    let out = eval(
        &mut s,
        "const g = document.getElementById('c').getContext('2d'), at = (x, y) => g.getImageData(x, y, 1, 1).data[3];
         const out = [];
         g.beginPath(); g.roundRect(0, 0, 64, 64, 32); g.fill();
         out.push(at(1, 1), at(62, 62), at(32, 32), at(32, 1));
         g.clearRect(0, 0, 64, 64);
         const p = new Path2D(); p.moveTo(4, 4); p.quadraticCurveTo(32, 60, 60, 4); p.closePath();
         g.fill(p); g.fill(new Path2D(p)); out.push(at(32, 28), at(32, 36));
         g.clearRect(0, 0, 64, 64);
         const r = new Path2D(); r.rect(0, 0, 64, 64); r.rect(16, 16, 32, 32); g.fill(r, 'evenodd'); out.push(at(4, 4), at(32, 32));
         return out.join();",
    );
    assert_eq!(out, "0,0,255,255,255,0,255,0");
}

#[test]
fn put_image_data_honours_the_dirty_rectangle() {
    let mut s = cpu_session("<canvas id=c width=8 height=8></canvas>");
    let out = eval(
        &mut s,
        "const g = document.getElementById('c').getContext('2d'), d = g.createImageData(8, 8);
         d.data.fill(255); g.putImageData(d, 0, 0, 2, 2, 3, 3);
         return [[1, 1], [2, 2], [4, 4], [5, 5]].map(([x, y]) => g.getImageData(x, y, 1, 1).data[3]).join();",
    );
    assert_eq!(out, "0,255,255,0");
}

#[test]
fn large_canvases_draw_on_the_gpu_and_small_ones_do_not() {
    let Some(mut h) = app("<canvas id=a width=200 height=200></canvas><canvas id=b width=20 height=20></canvas>") else { return };
    let out = run(
        &mut h,
        "for (const [id, colour] of [['a', '#ff0000'], ['b', '#0000ff']]) {
           const g = document.getElementById(id).getContext('2d'); g.fillStyle = colour; g.fillRect(0, 0, 500, 500);
         }
         await new Promise(requestAnimationFrame);
         return rendrix.gfx.stats().canvases.map(c => c.backend).join();",
    );
    assert_eq!(out, "gpu,cpu");
    pixel(&mut h, 100, 100, [255, 0, 0, 255]);
    pixel(&mut h, 10, 210, [0, 0, 255, 255]);
}

#[test]
fn drawing_every_frame_reads_nothing_back() {
    let Some(mut h) = app("<canvas id=a width=200 height=200></canvas>") else { return };
    run(
        &mut h,
        "const g = document.getElementById('a').getContext('2d');
         globalThis.draw = () => {
           g.clearRect(0, 0, 200, 200);
           for (let i = 0; i < 2000; i++) { g.fillStyle = i % 2 ? '#0a0' : '#00a'; g.fillRect(i % 200, (i * 7) % 200, 5, 5); }
         };",
    );
    for _ in 0..5 {
        h.session.js.eval("draw()").unwrap();
        h.screenshot();
    }
    let out = run(&mut h, "const s = rendrix.gfx.stats().canvas2d; return [s.primitives >= 8000, s.readbacks, s.passes <= 12].join();");
    assert_eq!(out, "true,0,true");
}

// ---------------------------------------------------------------------------------------------
// WebGPU
// ---------------------------------------------------------------------------------------------

#[test]
fn compute_shader_results_can_be_mapped() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE}
             const module = device.createShaderModule({{ code: `@group(0) @binding(0) var<storage, read_write> v: array<u32>;
               override scale: u32 = 1; @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3u) {{ v[id.x] = v[id.x] * scale + id.x; }}` }});
             const pipeline = await device.createComputePipelineAsync({{ layout: 'auto', compute: {{ module, constants: {{ scale: 3 }} }} }});
             const n = 1000, storage = device.createBuffer({{ size: n * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC, mappedAtCreation: true }});
             new Uint32Array(storage.getMappedRange()).fill(2); storage.unmap();
             const read = device.createBuffer({{ size: n * 4, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ }});
             const bind = device.createBindGroup({{ layout: pipeline.getBindGroupLayout(0), entries: [{{ binding: 0, resource: {{ buffer: storage }} }}] }});
             const enc = device.createCommandEncoder(), pass = enc.beginComputePass();
             pass.setPipeline(pipeline); pass.setBindGroup(0, bind); pass.dispatchWorkgroups(Math.ceil(n / 64)); pass.end();
             enc.copyBufferToBuffer(storage, 0, read, 0, n * 4);
             queue.submit([enc.finish()]);
             const p = read.mapAsync(GPUMapMode.READ), states = [read.mapState];
             await p; states.push(read.mapState);
             const a = new Uint32Array(read.getMappedRange()), ok = a.every((v, i) => v === 6 + i);
             read.unmap(); states.push(read.mapState, a.length);
             await queue.onSubmittedWorkDone();
             return [ok, ...states].join();"
        ),
    );
    assert_eq!(out, "true,pending,mapped,unmapped,0");
}

const TRIANGLE: &str = "const code = `struct Out { @builtin(position) p: vec4f, @location(0) c: vec4f }
   @vertex fn vs(@location(0) p: vec2f, @location(1) c: vec4f) -> Out { return Out(vec4f(p, 0, 1), c); }
   @fragment fn fs(v: Out) -> @location(0) vec4f { return v.c; }`;
 const module = device.createShaderModule({ code });
 const vertices = new Float32Array([-1, -1, 0, 1, 0, 1, 3, -1, 0, 1, 0, 1, -1, 3, 0, 1, 0, 1]);
 const vb = device.createBuffer({ size: vertices.byteLength, usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST });
 queue.writeBuffer(vb, 0, vertices);
 const pipelineFor = format => device.createRenderPipeline({ layout: 'auto',
   vertex: { module, entryPoint: 'vs', buffers: [{ arrayStride: 24, attributes: [{ shaderLocation: 0, offset: 0, format: 'float32x2' }, { shaderLocation: 1, offset: 8, format: 'float32x4' }] }] },
   fragment: { module, entryPoint: 'fs', targets: [{ format }] } });";

#[test]
fn webgpu_canvas_is_composited_with_the_page() {
    let Some(mut h) = app("<canvas id=c width=100 height=100></canvas><div style='position:absolute;left:0;top:0;width:20px;height:20px;background:#00f'></div>") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE} {TRIANGLE}
             const format = navigator.gpu.getPreferredCanvasFormat(), ctx = document.getElementById('c').getContext('webgpu');
             ctx.configure({{ device, format }});
             const pipeline = pipelineFor(format);
             const first = ctx.getCurrentTexture();
             const same = first === ctx.getCurrentTexture();
             const enc = device.createCommandEncoder();
             const pass = enc.beginRenderPass({{ colorAttachments: [{{ view: first.createView(), loadOp: 'clear', storeOp: 'store', clearValue: [1, 0, 0, 1] }}] }});
             pass.setPipeline(pipeline); pass.setVertexBuffer(0, vb); pass.setScissorRect(0, 0, 50, 100); pass.draw(3); pass.end();
             queue.submit([enc.finish()]);
             await new Promise(requestAnimationFrame);
             await new Promise(requestAnimationFrame);
             return [same, first === ctx.getCurrentTexture(), first.width, document.getElementById('c').getContext('2d')].join();"
        ),
    );
    // The last getCurrentTexture() call replaced the frame with an untouched, opaque black one.
    assert_eq!(out, "true,false,100,");
    pixel(&mut h, 30, 50, [0, 0, 0, 255]);
    pixel(&mut h, 10, 10, [0, 0, 255, 255]);
}

#[test]
fn webgpu_canvas_keeps_its_last_frame_and_feeds_canvas_2d() {
    let Some(mut h) = app("<canvas id=c width=100 height=100></canvas>") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE} {TRIANGLE}
             const el = document.getElementById('c'), ctx = el.getContext('webgpu');
             ctx.configure({{ device, format: 'rgba8unorm', alphaMode: 'premultiplied' }});
             const pipeline = pipelineFor('rgba8unorm');
             globalThis.paint = () => {{
               const enc = device.createCommandEncoder();
               const pass = enc.beginRenderPass({{ colorAttachments: [{{ view: ctx.getCurrentTexture().createView(), loadOp: 'clear', storeOp: 'store' }}] }});
               pass.setPipeline(pipeline); pass.setVertexBuffer(0, vb); pass.setScissorRect(0, 0, el.width / 2, el.height); pass.draw(3); pass.end();
               queue.submit([enc.finish()]);
             }};
             paint();
             const d = document.createElement('canvas'); d.width = d.height = 100;
             const g = d.getContext('2d'); g.drawImage(el, 0, 0);
             return [[...g.getImageData(10, 10, 1, 1).data], [...g.getImageData(90, 10, 1, 1).data], el.toDataURL().length > 100].join('|');"
        ),
    );
    assert_eq!(out, "0,255,0,255|0,0,0,0|true");
    pixel(&mut h, 10, 50, [0, 255, 0, 255]);
    pixel(&mut h, 90, 50, [255, 255, 255, 255]);
    h.wait(30);
    pixel(&mut h, 10, 50, [0, 255, 0, 255]);
    // Resizing drops the frame; the next one has the new size.
    assert_eq!(run(&mut h, "document.getElementById('c').width = 200; await new Promise(requestAnimationFrame); return 1;"), "1");
    pixel(&mut h, 10, 50, [255, 255, 255, 255]);
    assert_eq!(run(&mut h, "paint(); return document.getElementById('c').getContext('webgpu').getCurrentTexture().width;"), "200");
    pixel(&mut h, 90, 50, [0, 255, 0, 255]);
}

#[test]
fn validation_errors_reach_error_scopes_and_uncapturederror() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE}
             const out = [], scoped = async f => {{ device.pushErrorScope('validation'); const v = f(); const e = await device.popErrorScope(); return [v, e]; }};
             const kind = e => e === null ? 'none' : e.constructor.name;
             const [bad, e1] = await scoped(() => device.createBuffer({{ size: 16, usage: 0 }})); out.push(kind(e1));
             const [, e2] = await scoped(() => queue.writeBuffer(bad, 0, new Uint8Array(4))); out.push(kind(e2));
             const [ok, e3] = await scoped(() => device.createBuffer({{ size: 16, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.VERTEX }})); out.push(kind(e3));
             const [, e4] = await scoped(() => queue.writeBuffer(ok, 8, new Uint8Array(16))); out.push(kind(e4));
             const [, e5] = await scoped(() => {{ const enc = device.createCommandEncoder(); enc.copyBufferToBuffer(ok, 0, ok, 0, 16); queue.submit([enc.finish()]); }}); out.push(kind(e5));
             const [m, e6] = await scoped(() => device.createShaderModule({{ code: 'fn main() {{\\n  let x: f32 = nope;\\n}}' }}));
             const info = (await m.getCompilationInfo()).messages[0]; out.push(kind(e6), info.type, info.lineNum);
             let caught = 'none'; device.addEventListener('uncapturederror', e => {{ caught = kind(e.error); e.preventDefault(); }});
             device.createTexture({{ size: [0, 1], format: 'rgba8unorm', usage: 4 }}); await 0; await 0; out.push(caught);
             out.push(await device.createRenderPipelineAsync({{ layout: 'auto', vertex: {{ module: m }} }}).then(() => 'made', e => e.name + ':' + e.reason));
             const name = f => {{ try {{ f(); return 'ok'; }} catch (e) {{ return e.name; }} }};
             out.push(name(() => device.createTexture({{ size: [1, 1], format: 'rgba9unorm', usage: 4 }})), name(() => device.createTexture({{ size: [4, 4], format: 'bc1-rgba-unorm', usage: 4 }})));
             out.push(await device.popErrorScope().catch(e => e.name));
             return out.join();"
        ),
    );
    assert_eq!(out, "GPUValidationError,GPUValidationError,none,GPUValidationError,GPUValidationError,GPUValidationError,error,2,GPUValidationError,GPUPipelineError:validation,TypeError,TypeError,OperationError");
}

#[test]
fn hostile_ranges_and_misuse_are_errors_not_crashes() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE} {TRIANGLE}
             let errors = 0; device.addEventListener('uncapturederror', e => {{ errors++; e.preventDefault(); }});
             const target = device.createTexture({{ size: [8, 8], format: 'rgba8unorm', usage: 16 }}), pipeline = pipelineFor('rgba8unorm');
             const attempt = async f => {{
               const before = errors, enc = device.createCommandEncoder();
               const pass = enc.beginRenderPass({{ colorAttachments: [{{ view: target.createView(), loadOp: 'clear', storeOp: 'store' }}] }});
               pass.setPipeline(pipeline); pass.setVertexBuffer(0, vb); f(pass, enc);
               try {{ pass.end(); queue.submit([enc.finish()]); }} catch (e) {{ return e.name; }}
               await 0; await 0; return errors > before ? 'E' : '-';
             }};
             const out = [];
             out.push(await attempt(p => p.draw(3)));
             out.push(await attempt(p => p.setVertexBuffer(0, vb, 1e9)));
             out.push(await attempt(p => p.setVertexBuffer(0, vb, 0, 1e15)));
             out.push(await attempt(p => p.drawIndexed(3)));
             out.push(await attempt(p => p.drawIndirect(vb, 0)));
             out.push(await attempt((p, enc) => enc.copyBufferToBuffer(vb, 0, vb, 0, 4)));
             out.push(await attempt(p => p.setViewport(0, 0, 1e9, 1e9, 0, 1)));
             out.push(await attempt(p => p.popDebugGroup()));
             out.push(await attempt(p => {{ target.destroy(); p.draw(3); }}));
             const bundles = [];
             for (const f of [d => d.draw(3), d => {{ d.setPipeline(pipeline); d.draw(3); }}, d => {{ d.setPipeline(pipeline); d.setVertexBuffer(0, vb); d.draw(3); }}]) {{
               const before = errors, b = device.createRenderBundleEncoder({{ colorFormats: ['rgba8unorm'] }}); f(b); b.finish(); await 0; await 0; bundles.push(errors > before);
             }}
             out.push(bundles.join('/'));
             const map = device.createBuffer({{ size: 8, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }});
             out.push(await map.mapAsync(GPUMapMode.WRITE).catch(e => e.name));
             const p = map.mapAsync(GPUMapMode.READ); map.destroy(); out.push(await p.catch(e => e.name));
             return out.join();"
        ),
    );
    assert_eq!(out, "-,E,E,E,E,E,E,E,E,true/true/false,OperationError,AbortError");
}

#[test]
fn render_bundles_textures_and_canvas_sources_render() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE} {TRIANGLE}
             const usage = GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC | GPUTextureUsage.COPY_DST;
             const target = device.createTexture({{ size: [64, 4], format: 'rgba8unorm', usage }});
             const b = device.createRenderBundleEncoder({{ colorFormats: ['rgba8unorm'] }});
             b.setPipeline(pipelineFor('rgba8unorm')); b.setVertexBuffer(0, vb); b.draw(3);
             const bundle = b.finish();
             const read = async () => {{
               const buf = device.createBuffer({{ size: 1024, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ }}), enc = device.createCommandEncoder();
               enc.copyTextureToBuffer({{ texture: target }}, {{ buffer: buf, bytesPerRow: 256 }}, [64, 4]); queue.submit([enc.finish()]);
               await buf.mapAsync(GPUMapMode.READ); return new Uint8Array(buf.getMappedRange());
             }};
             const enc = device.createCommandEncoder();
             const pass = enc.beginRenderPass({{ colorAttachments: [{{ view: target.createView(), loadOp: 'clear', storeOp: 'store' }}] }});
             pass.executeBundles([bundle]); pass.end(); queue.submit([enc.finish()]);
             const out = [(await read()).subarray(0, 4).join()];
             const c = document.createElement('canvas'); c.width = 64; c.height = 4;
             const g = c.getContext('2d'); g.fillStyle = 'red'; g.fillRect(0, 0, 64, 2); g.fillStyle = 'blue'; g.fillRect(0, 2, 64, 2);
             queue.copyExternalImageToTexture({{ source: c, flipY: true }}, {{ texture: target }}, [64, 4]);
             let px = await read(); out.push(px.subarray(0, 4).join(), px.subarray(768, 772).join());
             queue.writeTexture({{ texture: target, origin: [1, 0] }}, new Uint8Array([1, 2, 3, 4]), {{}}, [1, 1]);
             px = await read(); out.push(px.subarray(4, 8).join());
             return out.join('|');"
        ),
    );
    assert_eq!(out, "0,255,0,255|0,0,255,255|255,0,0,255|1,2,3,4");
}

#[test]
fn features_and_limits_have_to_be_requested() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        "const a = await navigator.gpu.requestAdapter(), out = [];
         out.push(a.limits.maxTextureDimension2D >= 8192, a.info.description.length > 0);
         out.push(await a.requestDevice({ requiredFeatures: ['time-travel'] }).catch(e => e.name));
         out.push(await a.requestDevice({ requiredLimits: { maxTextureDimension2D: 1e7 } }).catch(e => e.name));
         out.push(await a.requestDevice({ requiredLimits: { maxNonsense: 1 } }).catch(e => e.name));
         const plain = await a.requestDevice(), big = await a.requestDevice({ requiredLimits: { maxTextureDimension2D: a.limits.maxTextureDimension2D } });
         out.push(plain.limits.maxTextureDimension2D, big.limits.maxTextureDimension2D === a.limits.maxTextureDimension2D, plain.features.size);
         if (a.features.has('timestamp-query')) {
           let e; try { plain.createQuerySet({ type: 'timestamp', count: 2 }); } catch (x) { e = x; } out.push(e.name);
           const t = await a.requestDevice({ requiredFeatures: ['timestamp-query'] }); t.createQuerySet({ type: 'timestamp', count: 2 });
         } else out.push('TypeError');
         // Objects of one device are foreign to another.
         const b = plain.createBuffer({ size: 4, usage: 8 }); big.pushErrorScope('validation'); big.queue.writeBuffer(b, 0, new Uint8Array(4)); out.push((await big.popErrorScope()).message.includes('different GPUDevice'));
         return out.join();",
    );
    assert_eq!(out, "true,true,TypeError,OperationError,OperationError,8192,true,0,TypeError,true");
}

#[test]
fn destroyed_devices_are_lost_and_release_their_memory() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE}
             const t = device.createTexture({{ size: [256, 256], format: 'rgba8unorm', usage: 4 }}), b = device.createBuffer({{ size: 4096, usage: 8 }});
             const out = [rendrix.gfx.stats().memory.bytes];
             b.destroy(); out.push(rendrix.gfx.stats().memory.bytes);
             device.pushErrorScope('validation'); queue.writeBuffer(b, 0, new Uint8Array(4)); out.push((await device.popErrorScope()).constructor.name);
             device.destroy();
             const info = await device.lost; out.push(info.reason, rendrix.gfx.stats().memory.bytes);
             device.createBuffer({{ size: 16, usage: 8 }}); device.createCommandEncoder().finish(); queue.submit([]);
             const other = await adapter.requestDevice(); other.pushErrorScope('validation');
             other.createBuffer({{ size: 16, usage: 8 }}); out.push(await other.popErrorScope());
             return out.join();"
        ),
    );
    assert_eq!(out, "266240,262144,GPUValidationError,destroyed,0,");
}

#[test]
fn memory_budget_turns_allocations_into_out_of_memory_errors() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE}
             rendrix.gfx.memoryBudget = 1 << 20;
             device.pushErrorScope('out-of-memory'); device.createBuffer({{ size: 2 << 20, usage: 8 }}); const a = await device.popErrorScope();
             device.pushErrorScope('out-of-memory'); device.createBuffer({{ size: 1 << 19, usage: 8 }}); const b = await device.popErrorScope();
             return [a.constructor.name, b, rendrix.gfx.memoryBudget].join();"
        ),
    );
    assert_eq!(out, "GPUOutOfMemoryError,,1048576");
}

#[test]
fn unreachable_resources_are_collected() {
    let Some(mut h) = app("") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE} globalThis.kept = [device, device.createBuffer({{ size: 16, usage: 8 }})];
             for (let i = 0; i < 100; i++) device.createBuffer({{ size: 1024, usage: 8 }});
             await 0; return 1;"
        ),
    );
    assert_eq!(out, "1");
    h.session.js.collect_garbage();
    h.wait(10);
    assert_eq!(run(&mut h, "return [rendrix.gfx.stats().resources.buffer, rendrix.gfx.stats().memory.bytes].join();"), "1,16");
}

#[test]
fn handles_mean_nothing_in_another_session() {
    let Some(mut a) = app("") else { return };
    let Some(mut b) = app("") else { return };
    let make = format!("{DEVICE} globalThis.device = device; globalThis.buf = device.createBuffer({{ size: 16, usage: 12 }}); return String(buf._h);");
    let handle = run(&mut a, &make);
    let own = run(&mut b, &make);
    assert_ne!(handle, own);
    let out = run(
        &mut b,
        &format!("buf._h = {handle}; device.pushErrorScope('validation'); device.queue.writeBuffer(buf, 0, new Uint8Array(4)); const e = await device.popErrorScope(); return e.message;"),
    );
    assert!(out.contains("another session"), "{out}");
    // Closing one session leaves the other working.
    drop(b);
    assert_eq!(run(&mut a, "device.pushErrorScope('validation'); device.queue.writeBuffer(buf, 0, new Uint8Array(4)); return await device.popErrorScope();"), "null");
}

#[test]
fn a_lost_device_is_replaced_and_script_is_told() {
    let Some(mut h) = app("<canvas id=c width=200 height=200></canvas>") else { return };
    let out = run(
        &mut h,
        &format!(
            "{DEVICE} globalThis.device = device; globalThis.log = [];
             device.lost.then(i => log.push(i.reason));
             const el = document.getElementById('c'), g = el.getContext('2d'); g.fillStyle = 'red'; g.fillRect(0, 0, 200, 200);
             for (const t of ['contextlost', 'contextrestored']) el.addEventListener(t, () => {{ log.push(t); if (t === 'contextrestored') {{ g.fillStyle = 'lime'; g.fillRect(0, 0, 200, 200); }} }});
             return 1;"
        ),
    );
    assert_eq!(out, "1");
    pixel(&mut h, 50, 50, [255, 0, 0, 255]);
    h.session.engine.borrow().gpu.as_ref().unwrap().health.mark_lost("simulated".into());
    h.wait(20);
    pixel(&mut h, 50, 50, [0, 255, 0, 255]);
    assert_eq!(
        run(&mut h, &format!("{DEVICE} device.pushErrorScope('validation'); device.createBuffer({{ size: 4, usage: 8 }}); log.push(await device.popErrorScope()); return log.sort().join();")),
        "contextlost,contextrestored,,unknown"
    );
}

#[test]
fn startup_scripts_can_wait_for_the_adapter() {
    let mut b = bundle("<script type=module src=main.js></script>");
    b.modules.insert("main.js".into(), "const a = await navigator.gpu.requestAdapter(); globalThis.found = a.info.description;".into());
    if rendrix_gfx::GpuContext::headless().is_err() {
        return;
    }
    let mut h = Headless::new(&b, (64, 64), 1.0).unwrap();
    h.settle(Duration::from_millis(200));
    assert!(matches!(h.session.js.eval("found"), Ok(Val::Str(s)) if !s.is_empty()));
}

// ---------------------------------------------------------------------------------------------
// rendrix.gfx
// ---------------------------------------------------------------------------------------------

const BOX: &str = "<div id=box style='width:100px;height:100px;background:#ff0000'></div><div id=other style='width:100px;height:100px;background:#0000ff'></div>";

#[test]
fn a_shader_draws_an_element_until_it_is_disposed() {
    let Some(mut h) = app(BOX) else { return };
    let out = run(
        &mut h,
        "globalThis.shader = rendrix.gfx.createShader({
           code: 'fn effect(in: EffectInput) -> vec4f { let c = sampleContent(in.uv); return vec4f(c.g, c.r * u.amount, u.tint.b, 1.0); }',
           uniforms: { amount: 1, tint: '#000080' } });
         globalThis.fx = shader.apply(document.getElementById('box'));
         return (await shader.ready) === shader;",
    );
    assert_eq!(out, "true");
    pixel(&mut h, 50, 50, [0, 255, 128, 255]);
    pixel(&mut h, 50, 150, [0, 0, 255, 255]);
    run(&mut h, "fx.set({ uniforms: { amount: 0.5 } });");
    pixel(&mut h, 50, 50, [0, 128, 128, 255]);
    run(&mut h, "fx.dispose(); fx.dispose();");
    pixel(&mut h, 50, 50, [255, 0, 0, 255]);
    // Disposing the shader takes every element with it, and nothing stays allocated.
    let out = run(
        &mut h,
        "for (const id of ['box', 'other']) shader.apply(document.getElementById(id));
         const before = rendrix.gfx.stats().resources; shader.dispose(); const after = rendrix.gfx.stats().resources;
         let thrown = ''; try { shader.apply(document.getElementById('box')); } catch (e) { thrown = e.name; }
         return JSON.stringify([before.effect ?? before.effects, Object.values(after).reduce((a, b) => a + b, 0), thrown]);",
    );
    assert_eq!(out, r#"[2,0,"InvalidStateError"]"#);
    pixel(&mut h, 50, 150, [0, 0, 255, 255]);
}

#[test]
fn shader_errors_point_at_the_application_s_line() {
    let Some(mut h) = app(BOX) else { return };
    let out = run(
        &mut h,
        r#"const code = ['fn effect(in: EffectInput) -> vec4f {', '  let a = 1.0;', '  return vec4f(nope, a, a, a);', '}'].join('\n');
           const s = rendrix.gfx.createShader({ code, label: 'broken' });
           const e = await s.ready.catch(e => e);
           return JSON.stringify([e.name, e.messages[0].line, e.messages[0].column, e.message.includes("shader 'broken'"), e.message.includes('return vec4f(nope')]);"#,
    );
    assert_eq!(out, r#"["ShaderError",3,16,true,true]"#);
    let out = run(
        &mut h,
        "const tries = [() => rendrix.gfx.createShader({}), () => rendrix.gfx.createShader({ code: 'fn main() {}' }),
           () => rendrix.gfx.createShader({ code: 'fn effect(in: EffectInput) -> vec4f { return vec4f(1); }', uniforms: { a: [1, 2, 3, 4, 5] } }),
           () => rendrix.gfx.createShader({ code: 'fn effect(in: EffectInput) -> vec4f { return vec4f(1); }' }).apply(null),
           () => rendrix.gfx.createShader({ code: 'fn effect(in: EffectInput) -> vec4f { return vec4f(1); }' }).apply(document.body, { uniforms: { b: 1 } })];
         return tries.map(f => { try { f(); return 'ok'; } catch (e) { return e.name; } }).join();",
    );
    assert_eq!(out, "TypeError,TypeError,TypeError,TypeError,TypeError");
    // What failed to compile leaves the page as it was.
    pixel(&mut h, 50, 50, [255, 0, 0, 255]);
}

#[test]
fn shader_textures_come_from_canvases_and_gpu_textures() {
    let Some(mut h) = app(BOX) else { return };
    run(
        &mut h,
        &format!(
            "{DEVICE} globalThis.c = document.createElement('canvas'); c.width = c.height = 4; globalThis.g = c.getContext('2d'); g.fillStyle = 'lime'; g.fillRect(0, 0, 4, 4);
             const s = rendrix.gfx.createShader({{ code: 'fn effect(in: EffectInput) -> vec4f {{ return textureSample(pic, linearSampler, in.uv); }}', textures: ['pic'] }});
             await s.ready;
             globalThis.a = s.apply(document.getElementById('box'), {{ textures: {{ pic: c }} }});
             const t = device.createTexture({{ size: [1, 1], format: 'rgba8unorm', usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST }});
             queue.writeTexture({{ texture: t }}, new Uint8Array([255, 255, 0, 255]), {{ bytesPerRow: 4 }}, [1, 1]);
             s.apply(document.getElementById('other'), {{ textures: {{ pic: t }} }});"
        ),
    );
    pixel(&mut h, 50, 50, [0, 255, 0, 255]);
    pixel(&mut h, 50, 150, [255, 255, 0, 255]);
    let n = "return Object.values(rendrix.gfx.stats().resources).reduce((a, b) => a + b, 0);";
    let before = run(&mut h, n);
    run(&mut h, "g.fillStyle = 'blue'; g.fillRect(0, 0, 4, 4); a.set({ textures: { pic: c } });");
    pixel(&mut h, 50, 50, [0, 0, 255, 255]);
    assert_eq!(run(&mut h, n), before, "an update reuses the texture");
}

#[test]
fn compute_kernels_return_typed_arrays() {
    let Some(mut h) = app(BOX) else { return };
    let out = run(
        &mut h,
        "const k = rendrix.gfx.createCompute({ code: `
           struct P { scale: f32, bias: f32 }
           @group(0) @binding(0) var<storage, read_write> data: array<f32>;
           @group(0) @binding(1) var<uniform> p: P;
           @compute @workgroup_size(4) fn main(@builtin(global_invocation_id) id: vec3u) { if (id.x < arrayLength(&data)) { data[id.x] = data[id.x] * p.scale + p.bias; } }` });
         const a = await k.run(2, [new Float32Array([1, 2, 3, 4, 5]), { uniform: new Float32Array([2, 1]) }]);
         const b = await Promise.all([1, 2, 3].map(n => k.run([2, 1, 1], [new Float32Array([n]), { uniform: new Float32Array([10, 0]) }])));
         const bad = await rendrix.gfx.createCompute({ code: '@compute fn main( {}' }).ready.catch(e => e.name + e.messages[0].line);
         const wrong = await k.run(1, [new Float32Array(1)]).catch(e => e.name);
         return JSON.stringify([a.length, [...a[0]], b.map(r => r[0][0]), bad, wrong]);",
    );
    assert_eq!(out, r#"[1,[3,5,7,9,11],[10,20,30],"ShaderError1","OperationError"]"#);
}

#[test]
fn shaders_survive_a_lost_device() {
    let Some(mut h) = app(BOX) else { return };
    run(
        &mut h,
        "const s = globalThis.s = rendrix.gfx.createShader({ code: 'fn effect(in: EffectInput) -> vec4f { return u.colour; }', uniforms: { colour: '#0f0' } });
         await s.ready; globalThis.a = s.apply(document.getElementById('box')); a.set({ uniforms: { colour: '#ff0' } });",
    );
    pixel(&mut h, 50, 50, [255, 255, 0, 255]);
    h.session.engine.borrow().gpu.as_ref().unwrap().health.mark_lost("simulated".into());
    h.wait(20);
    pixel(&mut h, 50, 50, [255, 255, 0, 255]);
    run(&mut h, "a.dispose();");
    pixel(&mut h, 50, 50, [255, 0, 0, 255]);
}

#[test]
fn an_animated_shader_keeps_frames_coming_only_while_it_is_shown() {
    let Some(mut h) = app(BOX) else { return };
    run(
        &mut h,
        "const s = globalThis.s = rendrix.gfx.createShader({ code: 'fn effect(in: EffectInput) -> vec4f { return vec4f(fract(in.time), 0.0, 0.0, 1.0); }' });
         await s.ready; globalThis.a = s.apply(document.getElementById('box'));",
    );
    h.screenshot();
    assert!(h.session.frame().continuous);
    run(&mut h, "document.getElementById('box').remove();");
    h.screenshot();
    h.wait(30);
    assert!(!h.session.frame().continuous);
}

#[test]
fn solid_and_radial_fills_share_a_draw() {
    // This pair in one draw call once hung the GPU.
    let Some(mut h) = app("<canvas id=a width=200 height=200></canvas>") else { return };
    run(
        &mut h,
        "const g = document.getElementById('a').getContext('2d'); g.fillStyle = '#0000ff'; g.fillRect(0, 0, 40, 40);
         const r = g.createRadialGradient(100, 100, 10, 100, 100, 50); r.addColorStop(0, '#ff0000'); r.addColorStop(1, '#00ff00');
         g.fillStyle = r; g.fillRect(50, 50, 150, 150);",
    );
    pixel(&mut h, 20, 20, [0, 0, 255, 255]);
    pixel(&mut h, 100, 100, [255, 0, 0, 255]);
    pixel(&mut h, 190, 190, [0, 255, 0, 255]);
}
