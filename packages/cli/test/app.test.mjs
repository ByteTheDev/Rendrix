import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import os from 'node:os';
import { spawnSync } from 'node:child_process';
import { mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import { buildApp, BuildError } from '../src/app/build.mjs';
import { init, clean, templateNames, findRuntime, packExecutable, MAGIC, pack } from '../src/app/commands.mjs';

async function project(files) {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-cli-test-'));
  const all = { 'rendrix.json': '{"name":"t","window":{"width":300,"height":200}}', 'index.html': '<html><body><div id=root></div><script type="module" src="src/main.ts"></script></body></html>', ...files };
  for (const [name, content] of Object.entries(all)) {
    await mkdir(path.dirname(path.join(dir, name)), { recursive: true });
    await writeFile(path.join(dir, name), content);
  }
  return dir;
}
const cleanup = dir => rm(dir, { recursive: true, force: true });

test('pack rejects path separators in versions before staging files', async () => {
  const dir = await project({ 'src/main.ts': 'export const value = 1;' });
  try {
    for (const appVersion of ['release/../other', 'release\\..\\other']) {
      await assert.rejects(pack(dir, {
        target: 'linux-x64', runtime: path.join(dir, 'index.html'), typecheck: false, appVersion,
      }), /invalid app version/i);
    }
  } finally { await cleanup(dir); }
});

test('compiles TypeScript to ES modules and rewrites imports to bundle paths', async () => {
  const dir = await project({
    'src/main.ts': "import { add } from './util';\nimport data from './data.json';\nimport type { Shape } from './types';\nconst s: Shape = { n: add(1, 2) };\nexport const out: number = s.n + data.k;",
    'src/util.ts': 'export const add = (a: number, b: number): number => a + b;',
    'src/types.ts': 'export interface Shape { n: number }',
    'src/data.json': '{"k": 4}',
    'logo.png': 'not really a png',
    'styles.css': 'body{margin:0}',
  });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.deepEqual(Object.keys(bundle.modules).sort(), ['src/data.json.js', 'src/main.js', 'src/util.js'], 'type-only imports vanish; json becomes a module');
    assert.match(bundle.modules['src/main.js'], /from ['"]\.\/util\.js['"]/);
    assert.match(bundle.modules['src/main.js'], /from ['"]\.\/data\.json\.js['"]/);
    assert.doesNotMatch(bundle.modules['src/main.js'], /: number|interface|import type/, 'types are erased');
    assert.match(bundle.html, /src="src\/main\.js"/);
    assert.equal(bundle.format, 'rendrix-app/1');
    assert.deepEqual([bundle.width, bundle.height], [300, 200]);
    assert.equal(bundle.assets['styles.css'].text, 'body{margin:0}');
    assert.ok(bundle.assets['logo.png'].base64, 'binary assets are base64');
    assert.ok(!('src/main.ts' in bundle.assets) && !('rendrix.json' in bundle.assets));
  } finally { await cleanup(dir); }
});

test('JS and TS take the same transpile path: identical logic compiles to identical output', async () => {
  const dir = await project({
    'tsconfig.json': '{"compilerOptions":{"strict":true,"module":"ESNext","target":"ES2022","moduleResolution":"bundler","noEmit":true,"lib":["ES2022","DOM"],"types":[]},"include":["src"]}',
    'src/main.ts': "import { add as t } from './fromTs';\nimport { add as j } from './fromJs';\nexport const out = t(1, 2) + j(1, 2);",
    'src/fromTs.ts': 'export const add = (a: number, b: number): number => a + b;',
    'src/fromJs.js': 'export const add = (a, b) => a + b;',
  });
  try {
    const { bundle } = await buildApp(dir, { typecheck: true });
    assert.equal(bundle.modules['src/fromTs.js'], bundle.modules['src/fromJs.js'], 'types are erased; JS is transpiled, not copied');
  } finally { await cleanup(dir); }
});

test('type-check gates TS always and JS only with checkJs', async () => {
  const tsconfig = '{"compilerOptions":{"strict":true,"module":"ESNext","target":"ES2022","moduleResolution":"bundler","noEmit":true,"lib":["ES2022","DOM"],"types":[]},"include":["src"]}';
  const tsDir = await project({ 'tsconfig.json': tsconfig, 'src/main.ts': "const n: number = 'not a number';\nexport {};" });
  try {
    await assert.rejects(buildApp(tsDir), /main\.ts.*TS2322/, 'dirty TS always fails the build');
  } finally { await cleanup(tsDir); }
  const jsDir = await project({
    'tsconfig.json': tsconfig,
    'index.html': '<html><body><script type="module" src="src/main.js"></script></body></html>',
    'src/main.js': "/** @type {number} */\nconst n = 'not a number';\nexport default n;",
  });
  try {
    const { bundle } = await buildApp(jsDir);
    assert.ok(bundle.modules['src/main.js'], 'dirty JS passes by default (checkJs off)');
    await assert.rejects(buildApp(jsDir, { checkJs: true }), /main\.js.*TS2322/, 'dirty JS fails with checkJs opt-in');
  } finally { await cleanup(jsDir); }
});
test('dynamic import() specifiers are rewritten; variable specifiers pass through', async () => {
  const dir = await project({
    'src/main.ts': "const a = await import('./chunk.ts');\nexport const out: number = a.value;\nexport function load(name: string) { return import(name); }",
    'src/chunk.ts': 'export const value = 41;',
  });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.ok(bundle.modules['src/chunk.js'], 'dynamically imported chunk is bundled (compile follows dynamic edges)');
    assert.match(bundle.modules['src/main.js'], /import\(['"]\.\/chunk\.js['"]\)/, 'static dynamic-import specifier is rewritten to the bundle path');
    assert.match(bundle.modules['src/main.js'], /import\(name\)/, 'variable specifier is left for the runtime loader');
  } finally { await cleanup(dir); }
});

test('bundles carry source maps with project-relative sources and clean module output', async () => {
  const dir = await project({
    'src/main.ts': "import { add } from './util';\nconst n: number = add(1, 2);\nexport default n;",
    'src/util.ts': 'export const add = (a: number, b: number): number => a + b;',
  });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.equal(bundle.format, 'rendrix-app/1', 'no format bump: sourceMaps is an additive field');
    for (const key of ['src/main.js', 'src/util.js']) {
      const map = bundle.sourceMaps[key];
      assert.ok(map && map.version === 3, `${key} has a v3 map`);
      assert.deepEqual(map.sources, [key.replace(/\.js$/, '.ts')], 'sources rewritten to the original path');
      assert.ok(typeof map.mappings === 'string' && map.mappings.length > 0, 'mappings present');
      assert.ok(!('sourcesContent' in map), 'sourcesContent dropped to keep bundles lean');
      assert.doesNotMatch(bundle.modules[key], /sourceMappingURL/, 'no dangling map reference in executed source');
    }
  } finally { await cleanup(dir); }
});

test('TSX compiles to the rendrix JSX runtime', async () => {
  const dir = await project({ 'src/main.ts': "import './view.tsx';", 'src/view.tsx': 'const el = <div class="a">hi</div>; export default el;' });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.match(bundle.modules['src/view.js'], /from "rendrix\/jsx-runtime"/);
    assert.match(bundle.modules['src/view.js'], /_jsx\("div"/);
  } finally { await cleanup(dir); }
});

test("a per-file @jsxImportSource pragma bundles that package's jsx-runtime", async () => {
  // The JSX transform synthesizes an import the source never contains, so it is only visible
  // in the emitted JavaScript. A file that names its own runtime must still bundle, and the
  // runtime module must travel with it rather than survive as a bare specifier.
  const dir = await project({
    'src/main.ts': 'import "./view.tsx";\nexport {};',
    'src/view.tsx': '/** @jsxImportSource my-runtime */\nexport const el = <div class="a">hi</div>;',
    'node_modules/my-runtime/package.json': JSON.stringify({
      name: 'my-runtime', version: '1.0.0', type: 'module',
      exports: { '.': './index.js', './jsx-runtime': './jsx-runtime.js' },
    }),
    'node_modules/my-runtime/index.js': 'export const marker = 1;\n',
    'node_modules/my-runtime/jsx-runtime.js': 'export const jsx = (type, props) => ({ type, props });\nexport const jsxs = jsx;\nexport const Fragment = Symbol("f");\n',
  });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    const view = bundle.modules['src/view.js'];
    assert.match(view, /_jsx\("div"/, 'the pragma keeps the JSX transform');
    assert.doesNotMatch(view, /from ["']my-runtime\/jsx-runtime["']/, 'no bare specifier survives into the bundle');
    const runtimeKey = Object.keys(bundle.modules).find(k => k.includes('my-runtime') && k.endsWith('jsx-runtime.js'));
    assert.ok(runtimeKey, `the runtime module is bundled, got: ${Object.keys(bundle.modules)}`);
    const target = view.match(/from ["']([^"']*jsx-runtime\.js)["']/);
    assert.ok(target, `the emitted import points at the bundled runtime, got: ${view}`);
    assert.ok(target[1].startsWith('../'), 'the runtime import is rewritten to a bundle path');
  } finally { await cleanup(dir); }
});

test('type errors fail the build with file:line:column diagnostics', async () => {
  const dir = await project({
    'src/main.ts': "const n: number = 'not a number';\nexport {};",
    'tsconfig.json': '{"compilerOptions":{"strict":true,"module":"ESNext","target":"ES2022","moduleResolution":"bundler","noEmit":true,"lib":["ES2022","DOM"],"types":[]},"include":["src"]}',
  });
  try {
    await assert.rejects(buildApp(dir), e => e instanceof BuildError && /src[\\/]main\.ts:1:7 - TS2322/.test(e.message));
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.ok(bundle.modules['src/main.js'], '--no-typecheck still emits');
  } finally { await cleanup(dir); }
});

test('syntax errors, missing files and unsupported imports are reported precisely', async () => {
  let dir = await project({ 'src/main.ts': 'const = ;' });
  try { await assert.rejects(buildApp(dir, { typecheck: false }), /Syntax errors:[\s\S]*main\.ts:1:/); } finally { await cleanup(dir); }
  dir = await project({ 'src/main.ts': "import './nope';" });
  try { await assert.rejects(buildApp(dir, { typecheck: false }), /cannot resolve '\.\/nope'/); } finally { await cleanup(dir); }
  dir = await project({ 'src/main.ts': "import fs from 'node:fs';" });
  try { await assert.rejects(buildApp(dir, { typecheck: false }), /not available in Rendrix/); } finally { await cleanup(dir); }
  dir = await project({ 'src/main.ts': "import 'left-pad';" });
  try { await assert.rejects(buildApp(dir, { typecheck: false }), /Cannot find package 'left-pad'/); } finally { await cleanup(dir); }
  dir = await project({ 'index.html': '<script type="module" src="src/missing.ts"></script>' });
  try { await assert.rejects(buildApp(dir, { typecheck: false }), /missing\.ts.*was not found/); } finally { await cleanup(dir); }
  await assert.rejects(buildApp(path.join(os.tmpdir(), 'definitely-not-a-project-xyz')), /rendrix\.json/);
});

test('resolves ESM packages from node_modules (exports map) and rejects CommonJS', async () => {
  const dir = await project({
    'src/main.ts': "import { hello } from 'greeter';\nimport sub from 'greeter/extra';\nhello(sub);",
    'node_modules/greeter/package.json': '{"name":"greeter","exports":{".":{"import":"./esm/index.js","require":"./cjs.js"},"./extra":"./esm/extra.js"}}',
    'node_modules/greeter/esm/index.js': "import { x } from './dep.js';\nexport const hello = s => x + s;",
    'node_modules/greeter/esm/dep.js': "export const x = 'hi ';",
    'node_modules/greeter/esm/extra.js': "export default 'there';",
    'node_modules/greeter/cjs.js': 'module.exports = {};',
  });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.ok(bundle.modules['node_modules/greeter/esm/index.js'] && bundle.modules['node_modules/greeter/esm/dep.js']);
    assert.match(bundle.modules['src/main.js'], /from ['"]\.\.\/node_modules\/greeter\/esm\/index\.js['"]/);
  } finally { await cleanup(dir); }
  const cjs = await project({ 'src/main.ts': "import x from 'oldlib';\nx;", 'node_modules/oldlib/package.json': '{"name":"oldlib","main":"index.js"}', 'node_modules/oldlib/index.js': 'module.exports = function(){};' });
  try { await assert.rejects(buildApp(cjs, { typecheck: false }), /CommonJS/); } finally { await cleanup(cjs); }
});

test('permissions and window config are validated and normalised', async () => {
  const dir = await project({ 'rendrix.json': '{"name":"p","window":{"width":10,"title":"T"},"permissions":{"network":true,"fs_read":["data"]}}', 'src/main.ts': '' });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.deepEqual(bundle.permissions, { network: true, fs_read: ['data'], fs_write: [], notifications: false, shortcuts: false, tray: false });
    assert.equal(bundle.width, 960, 'out-of-range width falls back to the default');
    assert.equal(bundle.title, 'T');
  } finally { await cleanup(dir); }
  const bad = await project({ 'rendrix.json': '{"name":"1bad name"}', 'src/main.ts': '' });
  try { await assert.rejects(buildApp(bad, { typecheck: false }), /"name" must be/); } finally { await cleanup(bad); }
});

test('packExecutable appends a trailer and replaces an existing one', async () => {
  const dir = await mkdtemp(path.join(os.tmpdir(), 'rendrix-pack-test-'));
  try {
    const runtime = path.join(dir, 'rt.bin');
    await writeFile(runtime, Buffer.from('MZ-fake-runtime'));
    const out = path.join(dir, 'app.bin');
    await packExecutable(runtime, { format: 'rendrix-app/1', name: 'one' }, out);
    await packExecutable(out, { format: 'rendrix-app/1', name: 'two' }, out);
    const bytes = await readFile(out);
    assert.ok(bytes.subarray(0, 15).equals(Buffer.from('MZ-fake-runtime')));
    assert.ok(bytes.subarray(bytes.length - 8).equals(MAGIC));
    const len = Number(bytes.readBigUInt64LE(bytes.length - 16));
    assert.equal(JSON.parse(bytes.subarray(bytes.length - 16 - len, bytes.length - 16).toString()).name, 'two');
    assert.equal(bytes.length, 15 + len + 16, 'the first bundle was replaced, not stacked');
  } finally { await cleanup(dir); }
});

test('`rendrix init` scaffolds a project that type-checks and builds', async () => {
  const dir = path.join(await mkdtemp(path.join(os.tmpdir(), 'rendrix-init-test-')), 'my-app');
  try {
    await init(dir, {});
    const { bundle } = await buildApp(dir, { typecheck: true });
    assert.equal(bundle.name, 'my-app');
    assert.match(bundle.modules['src/main.js'], /Hello, Rendrix/);
    await assert.rejects(init(dir, {}), /not empty/);
  } finally { await cleanup(path.dirname(dir)); }
});

test('a compiled bundle runs in the real runtime and responds to a scripted click', { skip: !findRuntime() && 'runtime binary not built' }, async () => {
  const dir = await project({
    'index.html': '<html><head><style>body{margin:0} #b{width:80px;height:30px}</style></head><body><button id="b">go</button><script type="module" src="src/main.ts"></script></body></html>',
    'src/main.ts': "let n = 0;\nconst b = document.getElementById('b') as HTMLButtonElement;\nb.addEventListener('click', () => { n += 1; b.textContent = 'n=' + n; });",
  });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    const bundlePath = path.join(dir, 't.rdxapp');
    await writeFile(bundlePath, JSON.stringify(bundle));
    const script = path.join(dir, 'steps.json');
    await writeFile(script, JSON.stringify([
      { type: 'click', selector: '#b' }, { type: 'click', selector: '#b' },
      { type: 'expect', js: "document.getElementById('b').textContent", equals: 'n=2' },
    ]));
    const r = spawnSync(findRuntime(), ['run', bundlePath, '--headless', '--script', script, '--size', '300x200'], { encoding: 'utf8' });
    assert.equal(r.status, 0, r.stderr + r.stdout);
    assert.match(r.stdout, /\[expect\] ok/);
  } finally { await cleanup(dir); }
});

test('every init template type-checks, builds and starts headlessly', async () => {
  assert.deepEqual(templateNames(), ['3d', 'app', 'chat', 'console', 'dashboard', 'database', 'form', 'kanban', 'list-detail', 'music', 'notes', 'service', 'settings', 'shader-playground', 'utility', 'webgpu']);
  const root = await mkdtemp(path.join(os.tmpdir(), 'rendrix-cli-tpl-'));
  try {
    for (const template of templateNames()) {
      const dir = path.join(root, template);
      await init(dir, { template });
      const { bundle } = await buildApp(dir, { typecheck: true });
      assert.equal(bundle.name, template === '3d' ? 'app-3d' : template);
      const runtime = findRuntime();
      if (!runtime) continue;
      const out = path.join(root, `${template}.rdxapp`);
      await writeFile(out, JSON.stringify(bundle));
      const r = spawnSync(runtime, ['run', out, '--headless'], { encoding: 'utf8' });
      assert.equal(r.status, 0, r.stderr);
      assert.doesNotMatch(r.stdout + r.stderr, /Uncaught|\[error\]/);
    }
    await assert.rejects(init(path.join(root, 'nope'), { template: '../app' }), /unknown template .*available: 3d, app, chat, console/);
  } finally { await cleanup(root); }
});

test('clean removes generated folders only, and only inside a project', async () => {
  const dir = await project({ 'dist/t.rdxapp': 'x', '.rendrix/hot-update.json': '{}', 'src/main.ts': 'export {};' });
  const other = await mkdtemp(path.join(os.tmpdir(), 'rendrix-cli-other-'));
  try {
    assert.deepEqual(await clean(dir), ['dist', '.rendrix']);
    assert.equal(await readFile(path.join(dir, 'src/main.ts'), 'utf8'), 'export {};');
    await assert.rejects(readFile(path.join(dir, 'dist/t.rdxapp')));
    assert.deepEqual(await clean(dir), []);
    await mkdir(path.join(other, 'dist'));
    await writeFile(path.join(other, 'dist/keep'), 'k');
    await assert.rejects(clean(other), /no rendrix\.json/);
    assert.equal(await readFile(path.join(other, 'dist/keep'), 'utf8'), 'k');
  } finally { await cleanup(dir); await cleanup(other); }
});

test('permissions for desktop services reach the bundle and default to denied', async () => {
  const dir = await project({ 'rendrix.json': '{"name":"t","permissions":{"notifications":true,"tray":"yes"}}', 'src/main.ts': 'export {};' });
  try {
    const { bundle } = await buildApp(dir, { typecheck: false });
    assert.deepEqual([bundle.permissions.notifications, bundle.permissions.shortcuts, bundle.permissions.tray], [true, false, false]);
  } finally { await cleanup(dir); }
});
