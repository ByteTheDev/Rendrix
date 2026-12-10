// `rendrix-vue-adapter`: run Vue 3 components on Rendrix's DOM.
//
// Vue's runtime is host-agnostic: `createRenderer` takes the host operations (`nodeOps` +
// `patchProp`) and returns `createApp`/`render` backed by them. This package supplies those
// operations over Rendrix's real DOM — `document.createElement`, `insertBefore`,
// `setAttribute`, per-element `addEventListener` — so the real `@vue/runtime-core` drives
// the tree and `@vue/runtime-dom` (its browser nodeOps) is never used.
//
// The shim MUST evaluate before any `vue` module body runs: ES module evaluation is
// depth-first in source order, so this side-effect import stays on the first line.
import './shim.js';

export * from './vendor/vue.js';
import { createRenderer, h } from './vendor/vue.js';

// ----- host operations ------------------------------------------------------------------------

const CAMEL = /-(\w)/g;
const camel = (name) => (name.indexOf('-') < 0 ? name : name.replace(CAMEL, (_, c) => c.toUpperCase()));

// Style values that take a bare number in CSS (everything else gets `px`).
const UNITLESS = new Set([
  'opacity', 'zIndex', 'fontWeight', 'lineHeight', 'flex', 'flexGrow', 'flexShrink', 'order',
  'zoom', 'tabSize', 'gridRow', 'gridColumn', 'columnCount', 'strokeWidth',
]);

function cssText(style) {
  if (style == null) return '';
  if (typeof style === 'string') return style;
  if (Array.isArray(style)) return style.map(cssText).filter(Boolean).join('; ');
  return Object.keys(style)
    .filter((key) => style[key] != null && style[key] !== '')
    .map((key) => `${key.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase())}: ${style[key]}`)
    .join('; ');
}

function patchStyle(el, prev, next) {
  if (next == null || next === '') {
    el.setAttribute('style', '');
    return;
  }
  if (typeof next === 'string' || Array.isArray(next)) {
    el.setAttribute('style', cssText(next));
    return;
  }
  const old = prev && typeof prev === 'object' && !Array.isArray(prev) ? prev : {};
  const cur = next;
  for (const key of Object.keys(old)) {
    if (!(key in cur)) el.style[camel(key)] = '';
  }
  for (const key of Object.keys(cur)) {
    const value = cur[key];
    if (value == null || value === '') { el.style[camel(key)] = ''; continue; }
    el.style[camel(key)] = typeof value === 'number' && !UNITLESS.has(key) ? `${value}px` : String(value);
  }
}

function patchClass(el, next) {
  const value = Array.isArray(next) ? next.join(' ') : next == null ? '' : String(next);
  if (value) el.setAttribute('class', value);
  else el.removeAttribute('class');
}

// Event props arrive as `onClick`, `onClickCapture`, `onClickOnce`, `onClickPassive` (the
// compiled-template suffixes). Vue replaces the handler object on every patch, so the
// listener wrapper stays installed and reads the current one through a per-element map.
const MODIFIERS = ['Capture', 'Once', 'Passive'];

function parseEventKey(key) {
  let name = key.slice(2);
  const options = { capture: false, once: false, passive: false };
  for (;;) {
    const suffix = MODIFIERS.find((m) => name.endsWith(m) && name.length > m.length);
    if (!suffix) break;
    options[suffix.toLowerCase()] = true;
    name = name.slice(0, -suffix.length);
  }
  return { event: name.toLowerCase(), options };
}

function eventMap(el) {
  return el.__rv_events || (el.__rv_events = new Map());
}

function patchEvent(el, key, next) {
  const map = eventMap(el);
  const existing = map.get(key);
  if (typeof next !== 'function') {
    if (existing) {
      for (const [type, fn] of existing.listeners) el.removeEventListener(type, fn, existing.options);
      map.delete(key);
    }
    return;
  }
  if (existing) {
    existing.call = next;
    return;
  }
  const { event, options } = parseEventKey(key);
  const slot = { call: next, options, listeners: [] };
  const wrapper = function (hostEvent) {
    return slot.call.call(this, hostEvent);
  };
  slot.listeners.push([event, wrapper]);
  map.set(key, slot);
  el.addEventListener(event, wrapper, options);
}

const BOOLEAN_ATTRS = new Set([
  'disabled', 'checked', 'selected', 'readonly', 'required', 'multiple', 'autofocus', 'hidden',
  'novalidate', 'open', 'loop', 'muted', 'autoplay', 'controls', 'playsinline', 'async', 'defer',
  'inert', 'allowfullscreen',
]);
const RESERVED = /^(key|ref|onVnode|v-)/;

function patchProp(el, key, prev, next) {
  if (RESERVED.test(key)) return;
  if (key === 'class') return patchClass(el, next);
  if (key === 'style') return patchStyle(el, prev, next);
  if (key.startsWith('on') && key[2] && key[2] === key[2].toUpperCase()) return patchEvent(el, key, next);
  if (key === 'innerHTML') return void (el.innerHTML = next == null ? '' : next);
  if (key === 'textContent') return void (el.textContent = next == null ? '' : next);
  if (key === 'value') {
    // `value` is a live property on form controls (typing writes it too), so mirror it there
    // and keep the attribute for markup that reads it back.
    const value = next == null ? '' : String(next);
    if (el.value !== value) el.value = value;
    el.setAttribute('value', value);
    return;
  }
  if (key === 'checked' || key === 'selected' || key === 'indeterminate') {
    el[key] = !!next;
    if (next) el.setAttribute(key, '');
    else el.removeAttribute(key);
    return;
  }
  if (next == null || next === false) {
    el.removeAttribute(key);
    return;
  }
  if (BOOLEAN_ATTRS.has(key)) {
    el.setAttribute(key, next === true ? '' : String(next));
    return;
  }
  if (typeof next === 'object') return; // `form` refs and other runtime-only props
  el.setAttribute(key, String(next));
}

const nodeOps = {
  createElement(type) { return document.createElement(type); },
  createText(text) { return document.createTextNode(text); },
  createComment(text) { return document.createComment(text); },
  setText(node, text) { node.nodeValue = text; },
  setElementText(el, text) { el.textContent = text; },
  insert(child, parent, anchor) { parent.insertBefore(child, anchor || null); },
  remove(child) {
    const parent = child.parentNode;
    if (parent) parent.removeChild(child);
  },
  parentNode(node) { return node.parentNode; },
  nextSibling(node) { return node.nextSibling; },
  querySelector(selector) { return document.querySelector(selector); },
  setScopeId(el, id) { el.setAttribute(id, ''); },
  cloneNode(node) { return node.cloneNode(true); },
  // Only compiled templates with hoisted static content use this; the nodes become real DOM
  // nodes so later patches address them like any other child.
  insertStaticContent(content, parent, anchor) {
    const holder = document.createElement('div');
    holder.innerHTML = content;
    const first = holder.firstChild;
    let last = first;
    while (last && last.nextSibling) last = last.nextSibling;
    for (let node = first; node;) {
      const nextNode = node.nextSibling;
      parent.insertBefore(node, anchor || null);
      node = nextNode;
    }
    return [first, last];
  },
};

const renderer = createRenderer({ ...nodeOps, patchProp });

/** Mount `component` into `container`; returns an `unmount` closure. */
export function mount(component, container, props) {
  const app = renderer.createApp(component, props);
  app.mount(container);
  return () => app.unmount();
}

export const createApp = renderer.createApp;
export const render = renderer.render;
export { h };
