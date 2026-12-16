import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import os from 'node:os';
import { spawnSync } from 'node:child_process';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { buildApp, writeBundle } from '../../cli/src/app/build.mjs';
import { findRuntime } from '../../cli/src/app/commands.mjs';
import { ensureVendor, haveVue, PINS, VUE_BUILD } from '../scripts/vendor.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const adapterRoot = path.resolve(here, '..');
const fixture = path.join(here, 'fixture');

// Vue commits on the microtask queue, so the matrix asserts immediately after a click (the
// headless runner settles microtasks before each step) and uses one `wait` for the watcher.
const STEPS = [
  { type: 'expect', js: "document.getElementById('b').textContent", equals: 'n=0/0' },
  { type: 'expect', js: "document.getElementById('child').className + '|' + document.getElementById('child').style.color", equals: 'even|blue' },
  { type: 'expect', js: "document.querySelectorAll('#list .it').length", equals: '2' },
  { type: 'expect', js: "document.getElementById('echo').textContent", equals: 'echo:' },
  { type: 'click', selector: '#b' },
  { type: 'expect', js: "document.getElementById('b').textContent", equals: 'n=1/2' },
  { type: 'expect', js: "document.getElementById('child').className + '|' + document.getElementById('child').style.color + '|' + document.getElementById('child').textContent", equals: 'odd|red|c=1' },
  { type: 'click', selector: '#in' },
  { type: 'type', text: 'hello' },
  { type: 'expect', js: "document.getElementById('echo').textContent", equals: 'echo:hello' },
  { type: 'expect', js: "document.getElementById('in').value", equals: 'hello' },
  { type: 'eval', js: 'setShow(false)' },
  { type: 'expect', js: "document.getElementById('fb').textContent", equals: 'hidden' },
  // Vue mounts children before their parent, and the watcher fired on the click above.
  { type: 'expect', js: 'log.join("|")', equals: 'child-mounted:0|mounted|child-n:1|child-unmounted' },
  { type: 'eval', js: 'setN(3)' },
  { type: 'expect', js: "document.getElementById('b').textContent", equals: 'n=3/6' },
  { type: 'eval', js: 'setItems(["x","y","z"])' },
  { type: 'expect', js: "document.querySelectorAll('#list .it').length", equals: '3' },
  { type: 'expect', js: "document.querySelector('#list .it').textContent", equals: 'x' },
  { type: 'eval', js: 'dispose()' },
  { type: 'expect', js: "document.getElementById('root').childNodes.length", equals: '0' },
  { type: 'expect', js: 'log[log.length - 1]', equals: 'unmounted' },
];

const SKIP = (!findRuntime() && 'runtime binary not built') || (!haveVue() && 'vue not installed');

test('vendor copy is the pinned self-contained Vue runtime', { skip: !haveVue() && 'vue not installed' }, async () => {
  await ensureVendor();
  const vue = await import('../src/vendor/vue.js');
  assert.equal(vue.version, PINS.vue);
  assert.equal(typeof vue.createRenderer, 'function');
  assert.equal(typeof vue.defineComponent, 'function');
  assert.equal(typeof vue.h, 'function');
  assert.equal(VUE_BUILD, 'vue.runtime.esm-browser.prod.js');
});

test('shim installs SVGElement without a DOM', async () => {
  assert.equal(globalThis.SVGElement, undefined, 'precondition: no SVGElement in Node');
  await import('../src/shim.js');
  assert.ok(typeof globalThis.SVGElement === 'function', 'shim defines SVGElement');
  delete globalThis.SVGElement;
});

async function buildFixture() {
  const { bundle } = await buildApp(fixture, { typecheck: false });
  assert.ok(bundle.modules['src/main.js'], 'entry bundled');
  const keys = Object.keys(bundle.modules);
  assert.ok(keys.some((k) => k.endsWith('vendor/vue.js')), `vendored vue bundled, got: ${keys}`);
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-vue-test-'));
  const bundlePath = path.join(dir, 'app.rdxapp');
  await writeBundle(bundle, bundlePath);
  return { dir, bundlePath };
}

test('Vue component mounts, updates, listens, cleans up and unmounts in the real runtime', { skip: SKIP || undefined }, async () => {
  const { dir, bundlePath } = await buildFixture();
  try {
    const stepsPath = path.join(dir, 'steps.json');
    await writeFile(stepsPath, JSON.stringify(STEPS));
    const r = spawnSync(findRuntime(), ['run', bundlePath, '--headless', '--script', stepsPath, '--size', '300x200'], { encoding: 'utf8' });
    assert.equal(r.status, 0, (r.stderr || '') + (r.stdout || ''));
    assert.match(r.stdout, /\[expect\] ok/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

// The example under examples/ is the end-to-end proof a person can run: this builds it with
// the type-check on and replays its own scripted walk-through (list, detail, favourites, form, toast, filter) in the
// real runtime, so a change that breaks either half of the story fails here.
test('the vue-contacts example builds with the type-check and replays its walk-through', { skip: SKIP || undefined }, async () => {
  await ensureVendor();
  const example = path.resolve(adapterRoot, '..', '..', 'examples', 'vue-contacts');
  const { bundle } = await buildApp(example, { typecheck: true });
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-vue-contacts-'));
  try {
    const bundlePath = path.join(dir, 'app.rdxapp');
    await writeBundle(bundle, bundlePath);
    const r = spawnSync(findRuntime(), [
      'run', bundlePath, '--headless',
      '--script', path.join(example, 'e2e.json'),
      '--screenshot', path.join(dir, 'final.png'),
      '--size', '960x640',
    ], { encoding: 'utf8' });
    assert.equal(r.status, 0, (r.stderr || '') + (r.stdout || ''));
    assert.match((r.stdout || '') + (r.stderr || ''), /ran \d+ scripted steps/);
  } finally { await rm(dir, { recursive: true, force: true }); }
});
