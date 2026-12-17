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

test('unsupported properties, values and at-rules are reported with line numbers', () => {
  const f = lintCss('.a {\n  appearance: none;\n  colour: red;\n}\n.b { width: attr(data-w) }\n@property --x { syntax: "*"; }\n.c { width: calc(min(100%, 300px) - 2px); }\n.d { grid-template-columns: min(50%, 200px) 1fr }');
  assert.deepEqual(f.map(x => x.line), [2, 3, 5, 6, 7, 8]);
  assert.match(f[0].message, /appearance/);
  assert.match(f[2].message, /attr\(\)/);
  assert.match(f[3].message, /@property/);
  assert.match(f[4].message, /min\(\) mixing/);
  assert.match(f[5].message, /grid tracks/);
});

test('comments and strings do not confuse the linter', () => {
  assert.deepEqual(messages('/* resize: none; */ .a { content: "x; resize: both" }'), []);
});

test('lintHtml checks <style> blocks and style attributes with page line numbers', () => {
  const html = '<html>\n<head>\n<style>\n.a { resize: both }\n</style>\n</head>\n<body>\n<div style="colour: red; color: blue"></div>\n</body></html>';
  const f = lintHtml(html);
  assert.deepEqual(f.map(x => x.line), [4, 8]);
});

test('lintProjectCss walks css and html, skipping dist and dot-dirs', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-lint-'));
  try {
    await writeFile(path.join(dir, 'styles.css'), '.a { resize: both }');
    await writeFile(path.join(dir, 'index.html'), '<style>.b { colour: red }</style>');
    for (const d of ['dist', '.rendrix']) {
      await (await import('node:fs/promises')).mkdir(path.join(dir, d));
      await writeFile(path.join(dir, d, 'x.css'), '.c { resize: both }');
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
