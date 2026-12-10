#!/usr/bin/env node
// End-to-end proof of the devtools overlay, on the real runtime: build the counter example, run it
// headlessly with `--devtools`, assert the panel exists in the DOM with live engine numbers, then
// run the same app without the flag and require the two screenshots to differ — the panel is
// actually painted, not just narrated. `node scripts/devtools-smoke.mjs`
//
// Needs a built runtime (`npm run runtime`), exactly like the CLI's own runtime tests.
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { build, findRuntime } from '../packages/cli/src/app/commands.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const example = path.join(root, 'examples', 'app-counter');
const shots = path.join(root, '.rendrix-shots');
mkdirSync(shots, { recursive: true });

const runtime = findRuntime();
if (!runtime) {
  console.error('runtime not built: npm run runtime');
  process.exit(2);
}

const fail = (message) => { console.error(`devtools smoke: ${message}`); process.exit(1); };
const { out } = await build(example, { typecheck: false });

const steps = [
  { type: 'expect', js: "typeof __rendrixDevtools === 'object'", equals: 'true' },
  { type: 'expect', js: '__rendrixDevtools.state().visible', equals: 'true' },
  { type: 'expect', js: "document.querySelector('#__rendrix-devtools') !== null", equals: 'true' },
  { type: 'expect', js: "__rendrixDevtools.state().hasSnapshot", equals: 'true' },
  { type: 'expect', js: "__rendrixDevtools.describe(document.getElementById('increment')).startsWith('button#increment')", equals: 'true' },
  { type: 'expect', js: "__rendrixDevtools.boxModel(document.getElementById('increment')).includes('border-box')", equals: 'true' },
  // One expression: the eval step wraps its input in `const v = (...)`, so a statement list will not parse.
  { type: 'eval', js: "(() => { const el = document.getElementById('increment'); __rendrixDevtools.select(el); return __rendrixDevtools.boxModel(el); })()" },
  { type: 'wait', ms: 250 },
  { type: 'screenshot', path: 'devtools-overlay.png' },
];
const stepFile = path.join(shots, 'devtools-steps.json');
const { writeFileSync } = await import('node:fs');
writeFileSync(stepFile, JSON.stringify(steps, null, 2));

// `--screenshot` also sets the folder a scripted `screenshot` step writes into (its parent), which is
// how the panel shot lands in `.rendrix-shots/` instead of the working directory.
const withPanel = spawnSync(runtime, ['run', out, '--headless', '--devtools', '--script', stepFile, '--screenshot', path.join(shots, 'devtools-overlay.png'), '--size', '560x520'], { encoding: 'utf8' });
if (withPanel.status !== 0) fail(`the scripted devtools run exited ${withPanel.status}\n${withPanel.stdout}\n${withPanel.stderr}`);
if (!/\[devtools\] overlay open/.test(withPanel.stderr)) fail('the runtime did not report the overlay opening');
const panelShot = path.join(shots, 'devtools-overlay.png');
const panelBytes = readFileSync(panelShot);
if (statSync(panelShot).size < 5000) fail(`the overlay screenshot is suspiciously small (${panelBytes.length} bytes)`);

const plainShot = path.join(shots, 'devtools-none.png');
const plain = spawnSync(runtime, ['run', out, '--headless', '--screenshot', plainShot, '--size', '560x520'], { encoding: 'utf8' });
if (plain.status !== 0) fail(`the plain run exited ${plain.status}\n${plain.stderr}`);
const plainBytes = readFileSync(plainShot);
let differing = 0;
for (let i = 0; i < Math.min(panelBytes.length, plainBytes.length); i++) if (panelBytes[i] !== plainBytes[i]) differing++;
if (differing === 0) fail('the overlay screenshot is identical to the plain one: the panel did not paint');

console.log(`devtools smoke ok: ${steps.length} scripted checks passed, panel screenshot ${panelBytes.length} bytes, ` +
  `${differing} bytes differ from the plain run (${plainBytes.length} bytes)`);
