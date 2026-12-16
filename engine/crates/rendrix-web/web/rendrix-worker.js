// Rendrix web worker: hosts the wasm engine and runs the app's JavaScript.
//
// The app's prelude replaces `window`, `document`, `console`, `fetch`, timers, `postMessage`, ...
// on this worker's global. Everything this file needs from the real worker environment is captured
// first, before the engine starts, and used only through these bindings.

import init, { start } from './rendrix_web.js';

// Kick off the WASM download/compile at module evaluation, in parallel with the page fetching
// the app bundle. Previously the module only called `init()` after the bundle had arrived,
// serialising the two slowest parts of startup. The rejection is stored and re-thrown by the
// 'init' handler so it still reaches the page as an error event.
let wasmError = null;
const wasmReady = init().catch((e) => { wasmError = e; });

const post = self.postMessage.bind(self);
const addMessageListener = self.addEventListener.bind(self);
const realSetTimeout = self.setTimeout.bind(self);
// The app's prelude replaces `Worker`, `Blob` and `URL` on this realm's global with its own
// copies, so the platform's constructors are captured here, before the engine starts.
const realWorker = self.Worker;
const realBlob = self.Blob;
const realUrl = self.URL;
const realClearTimeout = self.clearTimeout.bind(self);
const realRaf = typeof self.requestAnimationFrame === 'function' ? self.requestAnimationFrame.bind(self) : null;
const realLog = self.console.error.bind(self.console);

let app = null;
let booting = false;
const early = [];

// ---- dedicated Workers ---------------------------------------------------------------------
// `WorkerRegistry` (wasm) resolves the spec to a bundle module and hands it here; the module runs
// in a real browser Worker. A module worker's own relative imports are rewritten to blob URLs,
// because a worker created from a blob has no bundle directory to resolve them against.

function resolveKey(base, spec, modules) {
  let joined;
  if (spec.startsWith('./') || spec.startsWith('../')) {
    const dir = base.includes('/') ? base.slice(0, base.lastIndexOf('/')) : '';
    const parts = dir ? dir.split('/') : [];
    for (const seg of spec.split('/')) {
      if (seg === '.' || seg === '') continue;
      if (seg === '..') parts.pop();
      else parts.push(seg);
    }
    joined = parts.join('/');
  } else {
    joined = spec.replace(/^\/+/, '');
  }
  for (const candidate of [joined, joined + '.js', joined + '/index.js', joined + '.mjs']) {
    if (modules[candidate] !== undefined) return candidate;
  }
  return null;
}

function moduleUrl(key, modules, cache) {
  if (cache.has(key)) return cache.get(key);
  let source = modules[key];
  if (source === undefined) throw new Error("Worker module '" + key + "' is not in the bundle");
  source = source.replace(/(\bfrom\s*|\bimport\s*\(\s*|\bimport\s+)(['"])([^'"]+)\2/g, (all, lead, quote, spec) => {
    const dep = resolveKey(key, spec, modules);
    if (dep === null) return all;
    return lead + quote + moduleUrl(dep, modules, cache) + quote;
  });
  const url = realUrl.createObjectURL(new realBlob([source], { type: 'text/javascript' }));
  cache.set(key, url);
  return url;
}

self.__rendrixEngineWorker = (key, kind, modulesJson) => {
  const modules = JSON.parse(modulesJson);
  if (kind === 'module') return new realWorker(moduleUrl(key, modules, new Map()), { type: 'module' });
  const url = realUrl.createObjectURL(new realBlob([modules[key] || ''], { type: 'text/javascript' }));
  return new realWorker(url);
};

// ---- frame loop ---------------------------------------------------------------------------

let framePending = false;
let wakeTimer = null;
let settle = 0; // frames to keep running after input: promise jobs only run once control returns

function requestFrame() {
  if (framePending || !app) return;
  framePending = true;
  if (realRaf) realRaf(tick); else realSetTimeout(() => tick(performance.now()), 16);
}

function wakeIn(ms) {
  if (wakeTimer !== null) realClearTimeout(wakeTimer);
  wakeTimer = realSetTimeout(() => { wakeTimer = null; requestFrame(); }, Math.max(0, ms));
}

const last = {};
// Scalars compare directly; only the two array fields need a structural compare. This used to
// JSON.stringify every field on every frame (the worker's hot path).
function changed(key, value) {
  if (last[key] === value) return false;
  last[key] = value;
  return true;
}
function samePair(a, b) {
  return !!a && !!b && a.length === b.length && a.every((v, i) => v === b[i]);
}
function sameRects(a, b) {
  if (!a || !b || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i], y = b[i];
    if (x.length !== y.length) return false;
    for (let j = 0; j < x.length; j++) if (x[j] !== y[j]) return false;
  }
  return true;
}

function tick() {
  framePending = false;
  if (!app) return;
  let report;
  try {
    report = JSON.parse(app.frame());
  } catch (e) {
    post({ t: 'error', message: String(e && e.message || e) });
    return;
  }
  const out = {};
  let dirty = false;
  if (report.cursor && changed('cursor', report.cursor)) { out.cursor = report.cursor; dirty = true; }
  if (changed('textInput', report.textInput)) { out.textInput = report.textInput; dirty = true; }
  if (!samePair(last.caret, report.caret)) { last.caret = report.caret; out.caret = report.caret; dirty = true; }
  if (report.title != null && changed('title', report.title)) { out.title = report.title; dirty = true; }
  if (report.textRects && !sameRects(last.textRects, report.textRects)) { last.textRects = report.textRects; out.textRects = report.textRects; dirty = true; }
  if (report.clipboard != null) { out.clipboard = report.clipboard; dirty = true; }
  if (report.notifications && report.notifications.length) { out.notifications = report.notifications; dirty = true; }
  if (report.storage && report.storage.length) { out.storage = report.storage; dirty = true; }
  if (report.external && report.external.length) { out.external = report.external; dirty = true; }
  if (report.quit) { out.quit = true; dirty = true; }
  if (report.repainted) { out.painted = true; dirty = true; }
  if (dirty) post({ t: 'frame', ...out });
  if (report.quit) { app = null; return; }
  if (settle > 0) { settle--; requestFrame(); }
  else if (report.continuous) requestFrame();
  else if (report.nextWakeMs != null) wakeIn(report.nextWakeMs);
}

// ---- messages from the page ---------------------------------------------------------------

function handle(m) {
  switch (m.t) {
    case 'ptr':
      if (m.k === 'move') app.pointer_move(m.x, m.y);
      else if (m.k === 'down') app.pointer_down(m.x, m.y, m.b);
      else app.pointer_up(m.x, m.y, m.b);
      break;
    case 'wheel': app.wheel(m.x, m.y, m.dx, m.dy); break;
    case 'touch':
      if (m.k === 'start') app.touch_start(m.id, m.x, m.y);
      else if (m.k === 'move') app.touch_move(m.id, m.x, m.y);
      else if (m.k === 'end') app.touch_end(m.id, m.x, m.y);
      else app.touch_cancel(m.id);
      break;
    case 'key':
      if (m.down) app.key_down(m.key, m.code, !!m.repeat, !!m.ctrl, !!m.shift, !!m.alt, !!m.meta);
      else app.key_up(m.key, m.code, !!m.ctrl, !!m.shift, !!m.alt, !!m.meta);
      break;
    case 'text': app.text_commit(m.text); break;
    case 'paste': app.paste(m.text); break;
    case 'resize': app.resize(m.w, m.h, m.dpr); break;
    case 'focus': app.set_window_focused(!!m.v); break;
    case 'env':
      if (m.safe) app.set_safe_area(m.safe[0], m.safe[1], m.safe[2], m.safe[3]);
      if (m.kb !== undefined) app.set_keyboard_height(m.kb);
      if (m.dark !== undefined) app.set_dark(!!m.dark);
      if (m.touchPoints !== undefined) app.set_max_touch_points(m.touchPoints);
      break;
    case 'pad': app.set_gamepad(m.i, m.id, Float32Array.from(m.buttons), Float32Array.from(m.axes)); break;
    case 'padOff': app.clear_gamepad(m.i); break;
    case 'prefs': app.set_media_prefs(!!m.reducedMotion, !!m.contrastMore, !!m.contrastLess); break;
    case 'notification': app.notification_event(m.id, m.k); break;
    case 'permission': app.set_notification_permission(m.v); break;
    case 'eval': post({ t: 'evalResult', id: m.id, value: app.eval(m.expr) }); break;
    default: break;
  }
  settle = Math.max(settle, 3);
  requestFrame();
}

addMessageListener('message', async (e) => {
  const m = e.data;
  if (!m || typeof m !== 'object') return;
  if (m.t === 'init') {
    if (booting) return;
    booting = true;
    try {
      await wasmReady;
      if (wasmError) throw wasmError;
      app = await start(m.canvas, m.bundle, m.w, m.h, m.dpr, m.permission, JSON.stringify(m.storage || {}), JSON.stringify(m.prefs || {}));
      post({ t: 'ready', adapter: app.adapter() });
      for (const q of early.splice(0)) handle(q);
      settle = 5;
      requestFrame();
    } catch (err) {
      realLog('[rendrix] start failed', err);
      post({ t: 'error', message: String(err && err.message || err) });
    }
    return;
  }
  if (app) { try { handle(m); } catch (err) { post({ t: 'error', message: String(err && err.message || err) }); } }
  else early.push(m);
});
