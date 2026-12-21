// Rendrix devtools overlay. Installed only under `--devtools`; nothing here runs otherwise.
//
// Everything it draws is ordinary DOM in the app's own document, so the overlay costs one
// stylesheet-less layer of nodes and no per-frame work of its own. Engine numbers arrive from
// Rust through `__rendrixDevtools.feed(json)`, which is the same `inspector::snapshot` the
// `--inspect` file dump uses; the runtime calls it a few times a second only while the panel is
// open. Element, box model and computed style come from the public DOM/`getComputedStyle` APIs.
(() => {
  'use strict';
  if (globalThis.__rendrixDevtools) return;

  const Z = '2147483600';
  const ACCENT = 'rgb(56, 189, 248)';
  const PANEL_BG = 'rgba(17, 24, 39, 0.96)';
  const TEXT = 'rgb(226, 232, 240)';
  const DIM = 'rgb(148, 163, 184)';
  // The properties `getComputedStyle` actually implements; the rest return "". Unknown names are
  // skipped rather than printed as blanks, so the panel never implies support it does not have.
  const STYLE_PROPS = [
    'display', 'position', 'z-index', 'opacity', 'overflow',
    'width', 'height', 'margin', 'padding', 'border', 'border-radius',
    'color', 'background-color', 'font', 'text-align', 'text-overflow',
    'transform', 'filter', 'box-shadow', 'gap', 'flex-direction',
  ];

  let root = null;
  let highlight = null;
  let panel = null;
  let status = null;
  let sections = null;
  let visible = false;
  let picking = false;
  let hovered = null;
  let selected = null;
  let snapshot = null;

  const node = (tag, css, text) => {
    const n = document.createElement(tag);
    if (css) n.setAttribute('style', css);
    if (text !== undefined) n.textContent = text;
    return n;
  };

  const label = (text) => node('div', `color:${DIM};font-size:10px;letter-spacing:0.04em;text-transform:uppercase;margin:8px 0 2px`, text);
  const line = (text) => node('div', `color:${TEXT};font-size:12px;line-height:1.45;white-space:pre-wrap;word-break:break-word`, text);

  const describe = (el) => {
    if (!el) return '(none)';
    const tag = String(el.tagName || (el.nodeType === 3 ? '#text' : '?')).toLowerCase();
    const id = el.getAttribute && el.getAttribute('id') ? '#' + el.getAttribute('id') : '';
    const cls = el.getAttribute && el.getAttribute('class') ? '.' + String(el.getAttribute('class')).trim().split(/\s+/).join('.') : '';
    return tag + id + cls;
  };

  const pathOf = (el) => {
    const parts = [];
    for (let n = el; n && n.getAttribute && parts.length < 8; n = n.parentElement) parts.unshift(describe(n));
    return parts.join(' > ');
  };

  const px = (v) => {
    const n = parseFloat(v);
    return Number.isFinite(n) ? n : 0;
  };
  // `padding: 8px` / `1px 2px 3px 4px` into [top, right, bottom, left].
  const sides = (value) => {
    const parts = String(value || '').trim().split(/\s+/).map(px);
    if (!parts.length) return [0, 0, 0, 0];
    if (parts.length === 1) return [parts[0], parts[0], parts[0], parts[0]];
    if (parts.length === 2) return [parts[0], parts[1], parts[0], parts[1]];
    if (parts.length === 3) return [parts[0], parts[1], parts[2], parts[1]];
    return [parts[0], parts[1], parts[2], parts[3]];
  };

  const ensure = () => {
    if (root && root.isConnected !== false) return;
    const host = document.body || document.documentElement;
    if (!host) return;
    root = node('div', `position:fixed;left:0;top:0;right:0;bottom:0;z-index:${Z};pointer-events:none;display:none`);
    root.setAttribute('id', '__rendrix-devtools');
    highlight = node('div', `position:fixed;pointer-events:none;border:1px solid ${ACCENT};background:rgba(56,189,248,0.12);display:none`);
    panel = node('div', `position:fixed;right:8px;top:8px;width:320px;max-height:calc(100% - 16px);overflow:auto;` +
      `background:${PANEL_BG};color:${TEXT};font-family:monospace;font-size:12px;padding:8px;border-radius:6px;` +
      `border:1px solid rgba(148,163,184,0.35);pointer-events:auto`);
    const bar = node('div', `display:flex;justify-content:space-between;align-items:center;margin-bottom:4px`);
    const pick = node('button', `font:inherit;padding:2px 6px;margin-right:4px;cursor:pointer`, 'Pick');
    pick.addEventListener('click', () => setPicking(!picking));
    const close = node('button', `font:inherit;padding:2px 6px;cursor:pointer`, 'Close');
    close.addEventListener('click', () => hide());
    const buttons = node('div', '');
    buttons.appendChild(pick);
    buttons.appendChild(close);
    bar.appendChild(node('span', `color:${ACCENT};font-weight:bold`, 'rendrix devtools'));
    bar.appendChild(buttons);
    status = line('F12 or Ctrl+Shift+I toggles. Pick, then click an element.');
    sections = node('div', '');
    panel.appendChild(bar);
    panel.appendChild(status);
    panel.appendChild(sections);
    root.appendChild(highlight);
    root.appendChild(panel);
    host.appendChild(root);
    pickButton = pick;
  };
  let pickButton = null;

  const show = () => {
    ensure();
    if (!root) return;
    visible = true;
    root.setAttribute('style', `position:fixed;left:0;top:0;right:0;bottom:0;z-index:${Z};pointer-events:none;display:block`);
    selected = selected || document.body || document.documentElement;
    render();
  };
  const hide = () => {
    visible = false;
    picking = false;
    hovered = null;
    if (root) root.setAttribute('style', `position:fixed;left:0;top:0;right:0;bottom:0;z-index:${Z};pointer-events:none;display:none`);
    if (highlight) highlight.setAttribute('style', 'display:none');
  };
  const toggle = () => (visible ? hide() : show());

  const setPicking = (on) => {
    picking = on;
    if (pickButton) pickButton.setAttribute('style', `font:inherit;padding:2px 6px;margin-right:4px;cursor:pointer` + (on ? `;background:${ACCENT};color:rgb(2,6,23)` : ''));
    updateStatus();
  };

  const at = (x, y) => {
    if (typeof document.elementFromPoint !== 'function') return null;
    let el = document.elementFromPoint(x, y);
    // Never pick the overlay itself.
    while (el && el.closest && el.closest('#__rendrix-devtools')) el = el.parentElement;
    return el;
  };

  const highlightOf = (el) => {
    if (!el || !highlight) return null;
    const r = el.getBoundingClientRect();
    if (!r || (!r.width && !r.height)) return null;
    highlight.setAttribute('style', `position:fixed;pointer-events:none;display:block;border:1px solid ${ACCENT};` +
      `background:rgba(56,189,248,0.12);left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px`);
    return r;
  };

  const boxModel = (el) => {
    const style = getComputedStyle(el);
    const padding = sides(style.padding);
    const border = sides(style.borderWidth || style.border);
    const margin = sides(style.margin);
    const r = el.getBoundingClientRect();
    const contentW = Math.max(0, r.width - padding[1] - padding[3] - border[1] - border[3]);
    const contentH = Math.max(0, r.height - padding[0] - padding[2] - border[0] - border[2]);
    const row = (name, v) => `${name.padEnd(7)} ${v.map((n) => String(Math.round(n)).padStart(4)).join(' ')}`;
    return [
      row('margin', margin),
      row('border', border),
      row('padding', padding),
      `content ${Math.round(contentW)} x ${Math.round(contentH)}`,
      `border-box ${Math.round(r.left)},${Math.round(r.top)} ${Math.round(r.width)} x ${Math.round(r.height)}`,
    ].join('\n');
  };

  const graphics = (g) => {
    const mb = (n) => `${((n || 0) / 1048576).toFixed(1)} MB`;
    const f = g.frame;
    const used = Object.entries(g.resources || {}).filter((r) => r[1]).map((r) => `${r[1]} ${r[0]}`).join(', ');
    sections.appendChild(label('graphics'));
    sections.appendChild(line([
      g.adapter ? `${g.adapter.description} (${g.adapter.backend})` : 'no GPU',
      f ? `draws ${f.draws}  passes ${f.passes}  instances ${f.instances}` : '',
      f ? `frame cpu ${f.cpu_micros}µs  gpu ${f.gpu_micros === null ? 'not measured' : Math.round(f.gpu_micros) + 'µs'}` : '',
      f ? `layers ${f.layers} (${f.layers_reused} from cache)  redrawn ${Math.round(100 * f.damaged_pixels / (f.pixels || 1))}%` : '',
      `textures ${mb(f && f.texture_bytes)}  canvas 2d ${mb(g.canvas2d.textureBytes)}  webgpu ${mb(g.memory.bytes)} of ${mb(g.memory.budget)}`,
      used ? `live: ${used}` : '',
      ...g.canvases.slice(0, 8).map((c) => `canvas ${c.width} x ${c.height}: ${c.backend}`),
      ...g.errors.concat(g.device_errors).slice(-3).map((e) => `error: ${typeof e === 'string' ? e : e.message}`),
    ].filter(Boolean).join('\n')));
  };

  const render = () => {
    if (!visible || !sections) return;
    while (sections.firstChild) sections.removeChild(sections.firstChild);
    const el = hovered || selected;
    sections.appendChild(label('element'));
    sections.appendChild(line(el ? pathOf(el) : 'pick an element'));
    if (el) {
      sections.appendChild(label('box model'));
      sections.appendChild(line(boxModel(el)));
      const style = getComputedStyle(el);
      const rows = [];
      for (const prop of STYLE_PROPS) {
        const v = style.getPropertyValue ? style.getPropertyValue(prop) : style[prop];
        if (v !== undefined && v !== null && v !== '') rows.push(`${prop}: ${v}`);
      }
      sections.appendChild(label(`computed style (${rows.length})`));
      sections.appendChild(line(rows.join('\n') || '(no supported properties)'));
    }
    if (snapshot) {
      const s = snapshot.stats || {};
      const js = snapshot.js || {};
      sections.appendChild(label('engine'));
      sections.appendChild(line([
        `frames ${s.frames}  restyle ${s.restyles}  layout ${s.layouts}`,
        `style ${s.last_style_micros}µs  layout ${s.last_layout_micros}µs  paint ${s.last_paint_micros}µs`,
        `nodes ${snapshot.node_count}  display items ${snapshot.display_items}`,
        `shape cache ${s.cache_hits}/${s.cache_len}  js heap ${Math.round((js.memory_bytes || 0) / 1024)} KiB`,
        snapshot.viewport ? `viewport ${snapshot.viewport.width} x ${snapshot.viewport.height} @${snapshot.viewport.scale}` : '',
        snapshot.recent_errors && snapshot.recent_errors.length ? `${snapshot.recent_errors.length} console error(s)` : '',
      ].filter(Boolean).join('\n')));
      if (snapshot.graphics) graphics(snapshot.graphics);
    }
    updateStatus();
  };

  const updateStatus = () => {
    if (!status) return;
    status.textContent = picking ? 'picking: click an element' : (hovered ? `${describe(hovered)} — click Pick to change` : 'F12 toggles. Pick, then click an element.');
  };

  const onKey = (event) => {
    const key = event.key;
    if (key === 'F12' || (key && key.toLowerCase() === 'i' && (event.ctrlKey || event.metaKey) && event.shiftKey)) {
      if (event.preventDefault) event.preventDefault();
      toggle();
    } else if (key === 'Escape' && visible) {
      if (picking) setPicking(false); else hide();
    }
  };

  const onMove = (event) => {
    if (!visible || !picking) return;
    const el = at(event.clientX, event.clientY);
    if (el === hovered) return;
    hovered = el;
    highlightOf(el);
    render();
  };

  const onPick = (event) => {
    if (!visible || !picking) return;
    if (event.preventDefault) event.preventDefault();
    if (event.stopPropagation) event.stopPropagation();
    const el = at(event.clientX, event.clientY);
    if (el) {
      selected = el;
      hovered = null;
      highlightOf(el);
      setPicking(false);
      render();
    }
  };

  // Registered once, at install time: the overlay must respond to F12 while it is closed.
  window.addEventListener('keydown', onKey);
  window.addEventListener('pointermove', onMove);
  window.addEventListener('pointerdown', onPick, true);

  globalThis.__rendrixDevtools = {
    /** True while the panel is open; the runtime polls this before paying for a snapshot. */
    wants: () => visible,
    /** Accept `inspector::snapshot` JSON and re-render the engine section. */
    feed: (json) => {
      try {
        snapshot = typeof json === 'string' ? JSON.parse(json) : json;
      } catch (e) {
        snapshot = null;
      }
      if (visible) render();
    },
    toggle,
    open: show,
    close: hide,
    pick: () => setPicking(true),
    select: (el) => {
      show();
      selected = el;
      hovered = null;
      highlightOf(el);
      render();
    },
    state: () => ({ visible, picking, selected: describe(selected), hovered: describe(hovered), hasSnapshot: !!snapshot }),
    /** Test hooks: describe and box-model text without opening the panel. */
    describe,
    pathOf,
    boxModel,
  };
})();
