import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import os from 'node:os';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { mkdtemp, writeFile, rm } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { lintCss, lintHtml } from '../src/app/css-lint.mjs';
import { supportedProperties } from '../scripts/gen-css-support.mjs';
import { lintProjectCss } from '../src/app/commands.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const cli = path.resolve(here, '..');
const messages = css => lintCss(css).map(f => f.message);

test('supported CSS produces no findings', () => {
  const css = `
    @import url("x.css");
    @font-face { font-family: X; src: url(x.woff) format("woff"); font-display: swap; unicode-range: U+0000-00FF; }
    :root { --gap: 8px; --brand: oklch(70% 0.1 200); }
    .a { display: grid; grid-template-columns: repeat(3, 1fr); gap: var(--gap); color: color-mix(in oklab, red 50%, blue); }
    .a::before { content: ""; }
    .b { width: clamp(200px, 40px, 600px); margin-inline: auto; padding-block: 4px 8px; -webkit-font-smoothing: antialiased; }
    .m { width: min(100%, 640px); padding: max(5%, 12px); height: clamp(200px, 50%, 80vh); }
    h1 { text-wrap: balance; } p { text-wrap: pretty; } table { border-collapse: collapse; border-spacing: 0; }
    .s { filter: drop-shadow(0 4px 8px rgb(0 0 0 / 0.3)) saturate(120%); }
    @media (max-width: 600px) { .a { grid-template-columns: 1fr; } }
    @keyframes spin { from { transform: rotate(0) } to { transform: rotate(360deg) } }
    @supports (display: grid) { .c { display: grid } }`;
  assert.deepEqual(lintCss(css), []);
});

test('modern CSS the engine now handles lints clean', () => {
  const css = `
    @property --angle { syntax: "<angle>"; inherits: false; initial-value: 0deg; }
    .a { appearance: none; accent-color: oklch(60% 0.2 250); color-scheme: light dark; color: light-dark(#111, #eee); }
    .b { width: calc(min(100%, 300px) - 2px); grid-template-columns: min(50%, 200px) 1fr; rotate: 0; }
    .c { width: attr(data-w px, 10px); z-index: round(up, 2.4); height: calc(10px * sin(30deg)); }
    .d { background: linear-gradient(red, blue); background-clip: text; -webkit-text-fill-color: transparent; mix-blend-mode: multiply; isolation: isolate; }
    .e { text-decoration: underline wavy; text-decoration-thickness: 2px; text-underline-offset: 3px; -webkit-text-stroke: 1px red; }
    .f { font-variant-numeric: tabular-nums; font-feature-settings: "ss01"; overflow-wrap: anywhere; hyphens: manual; vertical-align: middle; }
    .g { resize: both; scroll-behavior: smooth; scrollbar-width: thin; scrollbar-color: #888 transparent; list-style: square inside; }
    .h { border-image: linear-gradient(red, blue) 1; background-attachment: fixed; width: fit-content(300px); background-image: image-set(url(a.png) 1x); }
    .i { will-change: transform; contain: paint; content-visibility: auto; transition-behavior: allow-discrete; outline-style: dashed; }
    .j { text-indent: 2em; object-position: right top; border-inline: 1px solid; border-start-start-radius: 4px; translate: 4px; scale: 1.1; counter-reset: s; counter-increment: s; content: counter(s) ". " attr(title); }`;
  assert.deepEqual(messages(css), []);
});

test('engine positioning, motion, masks and variable fonts lint clean', () => {
  assert.deepEqual(messages(`
    .portrait { shape-outside: url("portrait.png"); shape-image-threshold: 0.5 }
    .a { shape-outside: circle(50%); anchor-name: --x; perspective: 400px; transform-style: preserve-3d; backface-visibility: hidden }
    .path { offset-path: path("M0 0 L20 20"); offset-distance: 50%; offset-rotate: auto }
    .b { position-anchor: --x; top: anchor(--x bottom); width: anchor-size(width); view-transition-name: hero }
    .c { scroll-snap-type: x mandatory; scroll-snap-align: start; animation-timeline: view() }
    .d { mask-size: 50% 100%; mask-position: center; mask-repeat: no-repeat; font-variation-settings: "wght" 620 }
  `), []);
});

test('unsupported properties and at-rules are reported with line numbers', () => {
  const f = lintCss(`.a {
  initial-letter: 2;
  colour: red;
}
@scope (.card) { .x { color: red } }
.c { field-sizing: content; }`);
  assert.deepEqual(f.map(x => x.line), [2, 3, 5, 6]);
  assert.match(f[0].message, /first letter/);
  assert.match(f[1].message, /colour/);
  assert.match(f[2].message, /@scope/);
  assert.match(f[3].message, /size the control/);
});

test('comments and strings do not confuse the linter', () => {
  assert.deepEqual(messages('/* zoom: 2; */ .a { content: "x; zoom: 2" }'), []);
});

test('lintHtml checks <style> blocks and style attributes with page line numbers', () => {
  const html = '<html>\n<head>\n<style>\n.a { zoom: 2 }\n</style>\n</head>\n<body>\n<div style="colour: red; color: blue"></div>\n</body></html>';
  const f = lintHtml(html);
  assert.deepEqual(f.map(x => x.line), [4, 8]);
});

test('lintProjectCss walks css and html, skipping dist and dot-dirs', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-lint-'));
  try {
    await writeFile(path.join(dir, 'styles.css'), '.a { zoom: 2 }');
    await writeFile(path.join(dir, 'index.html'), '<style>.b { colour: red }</style>');
    for (const d of ['dist', '.rendrix']) {
      await (await import('node:fs/promises')).mkdir(path.join(dir, d));
      await writeFile(path.join(dir, d, 'x.css'), '.c { zoom: 2 }');
    }
    const f = await lintProjectCss(dir);
    assert.deepEqual(f.map(x => x.file).sort(), ['index.html', 'styles.css']);
  } finally { await rm(dir, { recursive: true, force: true }); }
});

test('the design kit and every template lint clean', async () => {
  const files = [];
  const walk = d => { for (const e of readdirSync(d, { withFileTypes: true })) {
    const p = path.join(d, e.name);
    if (e.isDirectory()) walk(p); else if (/\.(css|html)$/.test(e.name)) files.push(p);
  } };
  walk(path.join(cli, 'ui')); walk(path.join(cli, 'templates'));
  const bad = [];
  for (const p of files) {
    const src = readFileSync(p, 'utf8');
    for (const f of p.endsWith('.css') ? lintCss(src) : lintHtml(src)) bad.push(`${path.relative(cli, p)}:${f.line} ${f.message}`);
  }
  assert.deepEqual(bad, []);
});

test('css-support.json matches the engine source', { skip: !existsSync(path.resolve(cli, '../../engine/crates/rendrix-css/src/properties.rs')) }, () => {
  const rust = readFileSync(path.resolve(cli, '../../engine/crates/rendrix-css/src/properties.rs'), 'utf8');
  const json = JSON.parse(readFileSync(path.join(cli, 'src/app/css-support.json'), 'utf8'));
  assert.deepEqual(json.properties, supportedProperties(rust), 'run node packages/cli/scripts/gen-css-support.mjs');
});
