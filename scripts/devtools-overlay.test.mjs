// The devtools overlay script, driven against a DOM stub so its panel, picker and feed path can be
// tested without a GPU or a window. `node --test scripts/devtools-overlay.test.mjs`.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const source = readFileSync(path.join(repo, 'engine', 'crates', 'rendrix-runtime', 'src', 'devtools', 'overlay.js'), 'utf8');

class StubNode {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.children = [];
    this.attributes = {};
    this.listeners = {};
    this.parentElement = null;
    this.textContent = '';
    this.rect = { left: 0, top: 0, width: 0, height: 0 };
  }
  setAttribute(name, value) { this.attributes[name] = String(value); }
  getAttribute(name) { return name in this.attributes ? this.attributes[name] : null; }
  appendChild(child) { child.parentElement = this; this.children.push(child); return child; }
  removeChild(child) {
    const i = this.children.indexOf(child);
    if (i >= 0) this.children.splice(i, 1);
    child.parentElement = null;
    return child;
  }
  get firstChild() { return this.children[0] ?? null; }
  addEventListener(type, fn) { (this.listeners[type] ||= []).push(fn); }
  dispatch(type, event) { for (const fn of this.listeners[type] || []) fn(event); }
  getBoundingClientRect() { return this.rect; }
  closest(selector) {
    for (let n = this; n; n = n.parentElement) if (n.attributes.id === selector.replace('#', '')) return n;
    return null;
  }
  // Walk the stub tree.
  find(predicate) {
    if (predicate(this)) return this;
    for (const c of this.children) { const hit = c.find(predicate); if (hit) return hit; }
    return null;
  }
  text() {
    return (this.textContent || '') + this.children.map((c) => c.text()).join('\n');
  }
}

function harness() {
  const body = new StubNode('body');
  const documentElement = new StubNode('html');
  documentElement.appendChild(body);
  const title = new StubNode('h1');
  title.textContent = 'app';
  title.rect = { left: 0, top: 0, width: 400, height: 60 };
  body.appendChild(title);
  const button = new StubNode('button');
  button.attributes.id = 'go';
  button.attributes.class = 'primary  big';
  button.rect = { left: 10, top: 20, width: 200, height: 100 };
  const styles = (el) => ({
    display: el === button ? 'inline-block' : 'block',
    padding: el === button ? '10px' : '0px',
    border: el === button ? '1px' : '0px',
    margin: el === button ? '8px 4px' : '0px',
    'background-color': 'rgb(1, 2, 3)',
    getPropertyValue(p) { return this[p] ?? ''; },
  });
  body.appendChild(button);
  let underCursor = button;
  const windowListeners = {};
  const sandbox = {
    document: {
      body, documentElement,
      createElement: (tag) => new StubNode(tag),
      elementFromPoint: () => underCursor,
      getElementById: (id) => body.find((n) => n.attributes.id === id),
    },
    window: {
      addEventListener: (type, fn) => { (windowListeners[type] ||= []).push(fn); },
    },
    getComputedStyle: (el) => styles(el),
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(source, sandbox);
  return {
    api: sandbox.__rendrixDevtools,
    body, button, title,
    key: (event) => { for (const fn of windowListeners.keydown || []) fn(event); },
    pointer: (type, event) => { for (const fn of windowListeners[type] || []) fn(event); },
    setCursor: (el) => { underCursor = el; },
    root: () => body.find((n) => n.attributes.id === '__rendrix-devtools'),
  };
}

test('nothing is attached until the panel is opened', () => {
  const h = harness();
  assert.equal(h.root(), null);
  assert.equal(h.api.wants(), false);
  assert.equal(h.api.state().visible, false);
});

test('F12 opens and closes the panel', () => {
  const h = harness();
  h.key({ key: 'F12' });
  assert.equal(h.api.state().visible, true);
  assert.ok(h.root(), 'the overlay root is in the document');
  assert.match(h.root().text(), /rendrix devtools/);
  h.key({ key: 'F12' });
  assert.equal(h.api.state().visible, false);
});

test('Ctrl+Shift+I toggles too, and Escape closes', () => {
  const h = harness();
  h.key({ key: 'i', ctrlKey: true, shiftKey: true });
  assert.equal(h.api.state().visible, true);
  h.key({ key: 'Escape' });
  assert.equal(h.api.state().visible, false);
});

test('picking selects the element under the cursor and never the overlay itself', () => {
  const h = harness();
  h.api.open();
  h.api.pick(); // no argument: start picking
  h.pointer('pointermove', { clientX: 20, clientY: 30 });
  h.pointer('pointerdown', { clientX: 20, clientY: 30, preventDefault() {}, stopPropagation() {} });
  const state = h.api.state();
  assert.equal(state.picking, false);
  assert.equal(state.selected, 'button#go.primary.big');
  assert.match(h.root().text(), /box model/);
  assert.match(h.api.pathOf(h.button), /body > button#go\.primary\.big/);
});

test('box model reports content, padding, border and margin from computed style', () => {
  const h = harness();
  const text = h.api.boxModel(h.button);
  assert.match(text, /margin\s+8\s+4\s+8\s+4/);
  assert.match(text, /border\s+1\s+1\s+1\s+1/);
  assert.match(text, /padding\s+10\s+10\s+10\s+10/);
  assert.match(text, /content 178 x 78/);
  assert.match(text, /border-box 10,20 200 x 100/);
});

test('the snapshot feed fills the engine section', () => {
  const h = harness();
  h.api.open();
  h.api.select(h.title);
  h.api.feed(JSON.stringify({
    viewport: { width: 800, height: 600, scale: 1 },
    stats: { frames: 42, restyles: 3, layouts: 2, last_style_micros: 11, last_layout_micros: 22, last_paint_micros: 33, shape_count: 7, cache_hits: 5, cache_len: 9 },
    node_count: 12,
    display_items: 8,
    js: { engine: 'quickjs', memory_bytes: 40960 },
    recent_errors: [],
  }));
  assert.equal(h.api.state().hasSnapshot, true);
  const text = h.root().text();
  assert.match(text, /frames 42\s+restyle 3\s+layout 2/);
  assert.match(text, /style 11µs\s+layout 22µs\s+paint 33µs/);
  assert.match(text, /nodes 12\s+display items 8/);
  assert.match(text, /js heap 40 KiB/);
  assert.match(text, /viewport 800 x 600 @1/);
});

test('a malformed feed does not throw', () => {
  const h = harness();
  h.api.open();
  h.api.feed('{not json');
  assert.equal(h.api.state().hasSnapshot, false);
});

test('installing twice leaves the first overlay in place', () => {
  const h = harness();
  h.api.open();
  const before = h.root();
  vm.runInContext(source, vm.createContext({ ...{}, document: { body: h.body, documentElement: h.body, createElement: () => new StubNode('div') }, window: { addEventListener() {} }, getComputedStyle: () => ({ getPropertyValue: () => '' }) }));
  assert.equal(h.root(), before);
});
